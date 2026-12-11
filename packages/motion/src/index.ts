// @krate/motion: animations for Krate with the API of Framer Motion
// (motion/react). This module is Krate source: `<motion.div>` elements are
// compiled into plain elements whose ref runs the engine
// (`@krate/motion/engine`, bundled like an npm dependency); the components
// and hooks below run in Krate components.

import type { MotionNamespace } from './motion-types.js';

/** `<motion.div>`, `<motion.svg>`, ... for every HTML and SVG element; `motion.create(Component)`. */
export const motion: MotionNamespace = motionNamespace;
/** The same elements as `motion`, for use with LazyMotion (Krate ships only the features each element uses either way). */
export const m: MotionNamespace = mNamespace;

export { AnimatePresence, MotionConfig, LayoutGroup, LazyMotion, domAnimation, domMin, domMax } from './components.js';
export * as Reorder from './reorder.js';
export { MotionScope } from './context.js';
export * from './hooks.js';
export type * from './types.js';
export type { MotionNamespace, HTMLMotionProps, SVGMotionProps, MotionComponent } from './motion-types.js';

// Engine bindings are imported, then exported: the build bundles the npm
// (vendor) bindings a page's code reads from the imports of Krate-source
// modules, so a binding only re-exported would not reach the page.
import {
  animate,
  stagger,
  scroll,
  scrollInfo,
  inView,
  hover,
  press,
  motionValue,
  MotionValue,
  isMotionValue,
  transform,
  interpolate,
  mix,
  wrap,
  clamp,
  progress,
  frame,
  cancelFrame,
  frameData,
  frameSteps,
  time,
  spring,
  inertia,
  keyframes,
  animationControls,
  easeIn,
  easeOut,
  easeInOut,
  circIn,
  circOut,
  circInOut,
  backIn,
  backOut,
  backInOut,
  anticipate,
  cubicBezier,
  steps,
  linear,
  mirrorEasing,
  reverseEasing,
  animateValue,
  MotionGlobalConfig,
  createScopedAnimate,
  transformValue,
  delay,
  distance,
  distance2D,
  pipe,
  noop,
  isValidMotionProp,
  isDragActive,
  useInView,
  useCycle,
  createReducedMotion,
  motionValueSignal,
  mNamespace,
  motionNamespace,
} from '@krate/motion/engine';
import { DragControls } from '@krate/motion/engine/drag';

export {
  animate,
  stagger,
  scroll,
  scrollInfo,
  inView,
  hover,
  press,
  motionValue,
  MotionValue,
  isMotionValue,
  transform,
  interpolate,
  mix,
  wrap,
  clamp,
  progress,
  frame,
  cancelFrame,
  frameData,
  frameSteps,
  time,
  spring,
  inertia,
  keyframes,
  animationControls,
  easeIn,
  easeOut,
  easeInOut,
  circIn,
  circOut,
  circInOut,
  backIn,
  backOut,
  backInOut,
  anticipate,
  cubicBezier,
  steps,
  linear,
  mirrorEasing,
  reverseEasing,
  animateValue,
  MotionGlobalConfig,
  createScopedAnimate,
  transformValue,
  delay,
  distance,
  distance2D,
  pipe,
  noop,
  isValidMotionProp,
  isDragActive,
  useInView,
  useCycle,
  createReducedMotion,
  motionValueSignal,
  DragControls,
};
export type { AnimationPlaybackControls, AnimationScope, Easing, EasingDefinition, ScrollInfo, ScrollOffset, SpringOptions } from '@krate/motion/engine';
