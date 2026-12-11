// @krate/scroll: smooth scrolling for Krate with the API of Lenis 1.3
// (`lenis`, `lenis/react`; `lenis/snap` is `@krate/scroll/snap`).
//
// This module is Krate source: <SmoothScroll> (alias ReactLenis) compiles
// with the page. The engine (`@krate/scroll/engine`) is plain TypeScript
// bundled like an npm dependency. In a "use client" component the build
// resolves @krate/scroll to `@krate/scroll/island` (Preact).

export * from './shared.js';
export { default } from '@krate/scroll/engine';
export {
  SmoothScroll,
  SmoothScroll as ReactLenis,
  KrateLenisScope as LenisContext,
  createLenis,
  createScrollState,
  useLenis,
} from './smooth-scroll.js';
export type {
  SmoothScrollProps,
  SmoothScrollProps as LenisProps,
  LenisRef,
  ScrollState,
  KrateLenisContext,
} from './smooth-scroll.js';
