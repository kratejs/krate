// AnimatePresence, MotionConfig, LayoutGroup and LazyMotion for Krate pages.
// They render their children as they are and give the motion elements of
// other components under them their scope through context. Elements written
// in the same JSX as the provider get the scope from compiled code directly.

import { createSignal } from '@krate/runtime';
import { __kmScope } from '@krate/motion/engine';
import { MotionScope } from './context.js';
import type { AnimatePresenceProps, FeatureBundle, LayoutGroupProps, LazyMotionProps, MotionConfigProps } from './types.js';

type WithScope<P> = P & { __kmScope?: unknown };

/**
 * Keeps elements removed by a conditional or a list in the page until their
 * `exit` animation has finished. `mode`: "sync" (enter and exit together),
 * "wait" (enter after the exit) or "popLayout" (take the leaving element out
 * of the layout at once).
 */
export function AnimatePresence(props: WithScope<AnimatePresenceProps>) {
  const parent = MotionScope.useContext();
  const [n] = createSignal(0);
  const scope = props.__kmScope || __kmScope('presence', () => props as Record<string, any>, parent);
  return <MotionScope.Provider value={{ s: scope, n: n() }}>{props.children}</MotionScope.Provider>;
}

/** Default `transition`, `reducedMotion` ("user", "always", "never") and `nonce` of the elements under it. */
export function MotionConfig(props: WithScope<MotionConfigProps>) {
  const parent = MotionScope.useContext();
  const [n] = createSignal(0);
  const scope = props.__kmScope || __kmScope('config', () => props as Record<string, any>, parent);
  return <MotionScope.Provider value={{ s: scope, n: n() }}>{props.children}</MotionScope.Provider>;
}

/** Groups layout animations; `id` namespaces the layoutId of the elements under it. */
export function LayoutGroup(props: WithScope<LayoutGroupProps>) {
  const parent = MotionScope.useContext();
  const [n] = createSignal(0);
  const scope = props.__kmScope || __kmScope('group', () => props as Record<string, any>, parent);
  return <MotionScope.Provider value={{ s: scope, n: n() }}>{props.children}</MotionScope.Provider>;
}

/**
 * Framer Motion's lazy feature loading. Krate already ships only the features
 * an element's props use (the compiler sees them), so `features` is accepted
 * as is; `strict` reports `motion` elements under it (use `m`).
 */
export function LazyMotion(props: WithScope<LazyMotionProps>) {
  const parent = MotionScope.useContext();
  const [n] = createSignal(0);
  const scope = props.__kmScope || __kmScope('lazy', () => props as Record<string, any>, parent);
  return <MotionScope.Provider value={{ s: scope, n: n() }}>{props.children}</MotionScope.Provider>;
}

/** Animations and gestures (hover, tap, focus, in view). */
export const domAnimation: FeatureBundle = { __features: ['animation', 'gestures'] };
/** Only animations. */
export const domMin: FeatureBundle = { __features: ['animation'] };
/** Everything: animations, gestures, drag and layout. */
export const domMax: FeatureBundle = { __features: ['animation', 'gestures', 'drag', 'layout'] };
