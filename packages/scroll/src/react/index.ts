// @krate/scroll in a real-React island (a module that renders a React
// reconciler library): the build resolves @krate/scroll here, so the same
// API renders with the React already on the page.

// @ts-expect-error react is not a dependency of this package (no types).
import * as React from 'react';
import { createLenisBindings, type HookLibrary, type LenisPropsBase, type LenisRef, type ScrollState } from '../bindings.js';
import type { Lenis, LenisContextValue, ScrollCallback } from '@krate/scroll/engine';

export * from '../shared.js';
export { default } from '@krate/scroll/engine';

const bindings = createLenisBindings(React as unknown as HookLibrary);

export type LenisProps = LenisPropsBase;
export type { LenisRef, ScrollState };

export const ReactLenis = bindings.ReactLenis as (props: LenisProps) => unknown;
export const SmoothScroll = ReactLenis;
export const LenisContext = bindings.LenisContext as { Provider: unknown; _value?: LenisContextValue | null };
export const useLenis = bindings.useLenis as (callback?: ScrollCallback, deps?: unknown[], priority?: number) => Lenis | undefined;
/** The nearest instance as a getter (a hook here). */
export const createLenis = bindings.createLenis as () => () => Lenis | undefined;
/** The scroll state as getters (a hook here: re-renders on every scroll event). */
export const createScrollState = bindings.createScrollState as (priority?: number) => ScrollState;
