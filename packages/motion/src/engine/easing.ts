// Easing functions. Ported from motion-utils (MIT, Copyright (c) 2018 Framer
// B.V.); the cubic bezier solver is adapted from Gaetan Renaudeau's
// bezier-easing (MIT). See NOTICE.

import { clamp, noop, wrap, type Easing } from './utils.js';

export type { Easing };
export type BezierDefinition = readonly [number, number, number, number];
export type EasingDefinition =
  | BezierDefinition
  | 'linear'
  | 'easeIn'
  | 'easeOut'
  | 'easeInOut'
  | 'circIn'
  | 'circOut'
  | 'circInOut'
  | 'backIn'
  | 'backOut'
  | 'backInOut'
  | 'anticipate';
export type EasingModifier = (easing: Easing) => Easing;

const calcBezier = (t: number, a1: number, a2: number): number => (((1 - 3 * a2 + 3 * a1) * t + (3 * a2 - 6 * a1)) * t + 3 * a1) * t;

function binarySubdivide(x: number, lower: number, upper: number, x1: number, x2: number): number {
  let currentX: number;
  let currentT: number;
  let i = 0;
  do {
    currentT = lower + (upper - lower) / 2;
    currentX = calcBezier(currentT, x1, x2) - x;
    if (currentX > 0) upper = currentT;
    else lower = currentT;
  } while (Math.abs(currentX) > 0.0000001 && ++i < 12);
  return currentT;
}

/** A cubic-bezier easing, like CSS `cubic-bezier(x1, y1, x2, y2)`. */
export function cubicBezier(x1: number, y1: number, x2: number, y2: number): Easing {
  if (x1 === y1 && x2 === y2) return noop;
  const tForX = (x: number): number => binarySubdivide(x, 0, 1, x1, x2);
  return (t) => (t === 0 || t === 1 ? t : calcBezier(tForX(t), y1, y2));
}

/** Mirrors an easing for the second half: easeIn becomes easeInOut. */
export const mirrorEasing: EasingModifier = (easing) => (p) => (p <= 0.5 ? easing(2 * p) / 2 : (2 - easing(2 * (1 - p))) / 2);

/** Reverses an easing: easeIn becomes easeOut. */
export const reverseEasing: EasingModifier = (easing) => (p) => 1 - easing(1 - p);

export const linear: Easing = noop;
export const easeIn: Easing = /*@__PURE__*/ cubicBezier(0.42, 0, 1, 1);
export const easeOut: Easing = /*@__PURE__*/ cubicBezier(0, 0, 0.58, 1);
export const easeInOut: Easing = /*@__PURE__*/ cubicBezier(0.42, 0, 0.58, 1);
export const circIn: Easing = (p) => 1 - Math.sin(Math.acos(p));
export const circOut: Easing = /*@__PURE__*/ reverseEasing(circIn);
export const circInOut: Easing = /*@__PURE__*/ mirrorEasing(circIn);
export const backOut: Easing = /*@__PURE__*/ cubicBezier(0.33, 1.53, 0.69, 0.99);
export const backIn: Easing = /*@__PURE__*/ reverseEasing(backOut);
export const backInOut: Easing = /*@__PURE__*/ mirrorEasing(backIn);
export const anticipate: Easing = (p) => ((p *= 2) < 1 ? 0.5 * backIn(p) : 0.5 * (2 - Math.pow(2, -10 * (p - 1))));

/** A stepped easing, like CSS `steps(n, direction)`. */
export function steps(numSteps: number, direction: 'start' | 'end' = 'end'): Easing {
  return (p) => {
    p = direction === 'end' ? Math.min(p, 0.999) : Math.max(p, 0.001);
    const expanded = p * numSteps;
    const rounded = direction === 'end' ? Math.floor(expanded) : Math.ceil(expanded);
    return clamp(0, 1, rounded / numSteps);
  };
}

const lookup: Record<string, Easing> = {
  linear,
  easeIn,
  easeInOut,
  easeOut,
  circIn,
  circInOut,
  circOut,
  backIn,
  backInOut,
  backOut,
  anticipate,
};

export const isBezierDefinition = (e: unknown): e is BezierDefinition => Array.isArray(e) && typeof e[0] === 'number';
export const isEasingArray = (e: unknown): e is Array<Easing | EasingDefinition> => Array.isArray(e) && typeof e[0] !== 'number';

/** Resolves an easing name, a bezier array or a function to a function. */
export function easingDefinitionToFunction(def: Easing | EasingDefinition | undefined): Easing {
  if (def === undefined) return noop;
  if (isBezierDefinition(def)) {
    const [x1, y1, x2, y2] = def;
    return cubicBezier(x1, y1, x2, y2);
  }
  if (typeof def === 'string') {
    const fn = lookup[def];
    if (!fn) throw new Error(`@krate/motion: invalid easing type '${def}'`);
    return fn;
  }
  return def;
}

export function getEasingForSegment(easing: any, i: number): any {
  return isEasingArray(easing) ? easing[wrap(0, easing.length, i)] : easing;
}
