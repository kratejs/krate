// Motion values derived from other motion values, shared by the Krate hooks
// and the Preact hooks: transform, spring, velocity, template, time, scroll.
// Ported from framer-motion and motion-dom (MIT, Copyright (c) 2018 Framer
// B.V.), see NOTICE.

import { acceleratedValues, JSAnimation } from './animation.js';
import { cancelFrame, frame } from './frameloop.js';
import { collectMotionValues, isMotionValue, motionValue, MotionValue, subscribeValue } from './motion-value.js';
import { transformProps } from './render.js';
import { scrollInfo, type ScrollInfoOptions } from './scroll.js';
import { transform, type InterpolateOptions } from './values.js';

/** A motion value combining `inputs` through `combine`, updated before each render after an input changes. */
export function combineMotionValues<O>(inputs: MotionValue<any>[], combine: () => O): MotionValue<O> {
  const value = motionValue(combine());
  subscribeValue(inputs, value, combine);
  return value;
}

/** A motion value computed by `fn` from the motion values it reads with `.get()`. */
export function computedMotionValue<O>(fn: () => O): MotionValue<O> {
  const collected: MotionValue<any>[] = [];
  collectMotionValues.current = collected;
  try {
    fn();
  } finally {
    collectMotionValues.current = undefined;
  }
  return combineMotionValues(collected, fn);
}

/**
 * useTransform: `(value, inputRange, outputRange, options)`, `(value, fn)`,
 * `([a, b], ([a, b]) => ...)` or `(() => a.get() * 2)`.
 */
export function transformMotionValue(input: any, rangeOrFn?: any, outputRange?: any[], options?: InterpolateOptions<any>): MotionValue<any> {
  if (typeof input === 'function') return computedMotionValue(input);
  if (isMotionValue(rangeOrFn)) throw new Error('@krate/motion: useTransform needs an input range array or a function');
  const fn = typeof rangeOrFn === 'function' ? rangeOrFn : transform(rangeOrFn, outputRange!, options);
  const values: MotionValue<any>[] = Array.isArray(input) ? input : [input];
  const latest: any[] = [];
  const combine = (): any => {
    latest.length = 0;
    for (let i = 0; i < values.length; i++) latest[i] = values[i].get();
    return Array.isArray(input) ? fn(latest) : fn(latest[0]);
  };
  return combineMotionValues(values, combine);
}

export interface SpringOptions {
  stiffness?: number;
  damping?: number;
  mass?: number;
  velocity?: number;
  restDelta?: number;
  restSpeed?: number;
  duration?: number;
  bounce?: number;
  visualDuration?: number;
}

const asNumber = (v: unknown): number => (typeof v === 'number' ? v : parseFloat(v as string));

/** Makes `value` spring to every value set on it, and follow `source` when it is a motion value. */
export function attachSpring(value: MotionValue<any>, source: any, options: SpringOptions = {}): () => void {
  const initial = value.get();
  let active: JSAnimation | null = null;
  let latest = initial;
  let setter: (v: any) => void = () => {};
  const unit = typeof initial === 'string' ? initial.replace(/[\d.-]/g, '') : undefined;
  const parse = (v: number): any => (unit ? v + unit : v);
  const stop = (): void => {
    if (active) {
      active.stop();
      active = null;
    }
  };
  const start = (): void => {
    stop();
    active = new JSAnimation({
      keyframes: [asNumber(value.get()), asNumber(latest)],
      velocity: value.getVelocity(),
      type: 'spring',
      restDelta: 0.001,
      restSpeed: 0.01,
      ...options,
      onUpdate: setter,
    } as any);
  };
  value.attach((v, set) => {
    latest = v;
    setter = (l) => set(parse(l));
    frame.postRender(start);
  }, stop);
  if (isMotionValue(source)) {
    const off = source.on('change', (v: any) => value.set(parse(asNumber(v))));
    const offDestroy = value.on('destroy', off);
    return () => {
      off();
      offDestroy();
    };
  }
  return stop;
}

/** A motion value that springs to its target (useSpring). */
export function springMotionValue(source: any, options?: SpringOptions): MotionValue<any> {
  const value = motionValue(isMotionValue(source) ? source.get() : source);
  attachSpring(value, source, options);
  return value;
}

/** A motion value of another motion value's velocity (useVelocity). */
export function velocityMotionValue(value: MotionValue<any>): MotionValue<number> {
  const velocity = motionValue(value.getVelocity());
  const update = (): void => {
    const latest = value.getVelocity();
    velocity.set(latest);
    if (latest) frame.update(update);
  };
  const off = value.on('change', () => {
    frame.update(update, false, true);
  });
  velocity.on('destroy', off);
  return velocity;
}

/** A string motion value from a template literal of motion values (useMotionTemplate). */
export function motionTemplate(fragments: TemplateStringsArray, ...values: Array<MotionValue<any> | string | number>): MotionValue<string> {
  const build = (): string => {
    let out = '';
    for (let i = 0; i < fragments.length; i++) {
      out += fragments[i];
      const v = values[i];
      if (v !== undefined && v !== null && v !== '') out += isMotionValue(v) ? v.get() : v;
    }
    return out;
  };
  return combineMotionValues(values.filter(isMotionValue) as MotionValue<any>[], build);
}

/** Calls `cb(timeSinceStart, delta)` every frame until the returned stop is called. */
export function animationFrame(cb: (time: number, delta: number) => void): () => void {
  let initial = 0;
  const tick = ({ timestamp, delta }: { timestamp: number; delta: number }): void => {
    if (!initial) initial = timestamp;
    cb(timestamp - initial, delta);
  };
  frame.update(tick, true);
  return () => cancelFrame(tick);
}

/** A motion value of the time (ms) since it was created, updated every frame (useTime). */
export function timeMotionValue(): [MotionValue<number>, () => void] {
  const t = motionValue(0);
  return [t, animationFrame((time) => t.set(time))];
}

export interface ScrollMotionValues {
  scrollX: MotionValue<number>;
  scrollY: MotionValue<number>;
  scrollXProgress: MotionValue<number>;
  scrollYProgress: MotionValue<number>;
}

export const createScrollMotionValues = (): ScrollMotionValues => ({
  scrollX: motionValue(0),
  scrollY: motionValue(0),
  scrollXProgress: motionValue(0),
  scrollYProgress: motionValue(0),
});

/** Feeds `values` from scroll of `container` (the page when unset); returns the stop. */
export function trackScroll(values: ScrollMotionValues, options: ScrollInfoOptions = {}): () => void {
  return scrollInfo((info) => {
    values.scrollX.set(info.x.current);
    values.scrollXProgress.set(info.x.progress);
    values.scrollY.set(info.y.current);
    values.scrollYProgress.set(info.y.progress);
  }, options);
}

/** will-change as a motion value: "transform" once a transform or compositor value animates. */
export class WillChangeMotionValue extends MotionValue<string> {
  isEnabled = false;
  add(name: string): void {
    if (transformProps.has(name) || acceleratedValues.has(name)) {
      this.isEnabled = true;
      this.set(this.isEnabled ? 'transform' : 'auto');
    }
  }
}
