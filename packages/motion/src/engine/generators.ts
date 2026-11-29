// Animation generators: tween keyframes, springs and inertia. A generator
// returns its value at a time t (ms). Ported from motion-dom (MIT, Copyright
// (c) 2018 Framer B.V.), see NOTICE.

import { easeInOut, easingDefinitionToFunction, isEasingArray, type Easing, type EasingDefinition } from './easing.js';
import { interpolate } from './values.js';
import { clamp, millisecondsToSeconds, mixNumber, progress, secondsToMilliseconds, velocityPerSecond, warnOnce } from './utils.js';

export interface GeneratorState<V> {
  done: boolean;
  value: V;
}

export interface KeyframeGenerator<V> {
  calculatedDuration: number | null;
  next(t: number): GeneratorState<V>;
  toString?(): string;
}

export interface GeneratorOptions {
  keyframes: any[];
  duration?: number;
  times?: number[];
  ease?: Easing | EasingDefinition | Array<Easing | EasingDefinition>;
  velocity?: number;
  stiffness?: number;
  damping?: number;
  mass?: number;
  bounce?: number;
  visualDuration?: number;
  restDelta?: number;
  restSpeed?: number;
  power?: number;
  timeConstant?: number;
  bounceDamping?: number;
  bounceStiffness?: number;
  modifyTarget?: (v: number) => number;
  min?: number;
  max?: number;
  [key: string]: any;
}

export type GeneratorFactory = ((options: GeneratorOptions) => KeyframeGenerator<any>) & {
  applyToOptions?: (options: any) => any;
};

/** Even 0-1 offsets for n keyframes. */
export function defaultOffset(arr: unknown[]): number[] {
  const offset = [0];
  fillOffset(offset, arr.length - 1);
  return offset;
}

export function fillOffset(offset: number[], remaining: number): void {
  const min = offset[offset.length - 1];
  for (let i = 1; i <= remaining; i++) offset.push(mixNumber(min, 1, progress(0, remaining, i)));
}

export const convertOffsetToTimes = (offset: number[], duration: number): number[] => offset.map((o) => o * duration);

/** A tween through keyframes (`times` and per-segment `ease` supported). */
export const keyframes: GeneratorFactory = ({ duration = 300, keyframes: values, times, ease = 'easeInOut' }) => {
  const fns = isEasingArray(ease) ? (ease as any[]).map(easingDefinitionToFunction) : easingDefinitionToFunction(ease as any);
  const state: GeneratorState<any> = { done: false, value: values[0] };
  const absolute = convertOffsetToTimes(times && times.length === values.length ? times : defaultOffset(values), duration);
  const map = interpolate(absolute, values, {
    ease: Array.isArray(fns) ? fns : values.map(() => fns || easeInOut).splice(0, values.length - 1),
  });
  return {
    calculatedDuration: duration,
    next(t) {
      state.value = map(t);
      state.done = t >= duration;
      return state;
    },
  };
};

export const maxGeneratorDuration = 20000;

/** The time (ms) a generator takes to settle, sampled every 50ms. */
export function calcGeneratorDuration(generator: KeyframeGenerator<any>): number {
  let duration = 0;
  const step = 50;
  let state = generator.next(duration);
  while (!state.done && duration < maxGeneratorDuration) {
    duration += step;
    state = generator.next(duration);
  }
  return duration >= maxGeneratorDuration ? Infinity : duration;
}

export function calcGeneratorVelocity(resolve: (t: number) => number, t: number, current: number): number {
  const prevT = Math.max(t - 5, 0);
  return velocityPerSecond(current - resolve(prevT), t - prevT);
}

/** A CSS `linear()` easing that samples `easing` every `resolution` ms. */
export function generateLinearEasing(easing: Easing, duration: number, resolution = 10): string {
  let points = '';
  const n = Math.max(Math.round(duration / resolution), 2);
  for (let i = 0; i < n; i++) points += Math.round(easing(i / (n - 1)) * 10000) / 10000 + ', ';
  return `linear(${points.substring(0, points.length - 2)})`;
}

/** Turns a generator into a 0-1 easing and its duration (s), for WAAPI. */
export function createGeneratorEasing(options: any, scale = 100, create: GeneratorFactory) {
  const generator = create({ ...options, keyframes: [0, scale] });
  const duration = Math.min(calcGeneratorDuration(generator), maxGeneratorDuration);
  return {
    type: 'keyframes',
    ease: (p: number) => generator.next(duration * p).value / scale,
    duration: millisecondsToSeconds(duration),
  };
}

export const springDefaults = {
  stiffness: 100,
  damping: 10,
  mass: 1,
  velocity: 0,
  duration: 800,
  bounce: 0.3,
  visualDuration: 0.3,
  restSpeed: { granular: 0.01, default: 2 },
  restDelta: { granular: 0.005, default: 0.5 },
  minDuration: 0.01,
  maxDuration: 10,
  minDamping: 0.05,
  maxDamping: 1,
};

const safeMin = 0.001;

function calcAngularFreq(undamped: number, ratio: number): number {
  return undamped * Math.sqrt(1 - ratio * ratio);
}

/** Finds stiffness and damping for a spring of `duration` (ms) and `bounce`. */
export function findSpring({ duration = springDefaults.duration, bounce = springDefaults.bounce, velocity = springDefaults.velocity, mass = springDefaults.mass }: any) {
  let envelope: (f: number) => number;
  let derivative: (f: number) => number;
  warnOnce(duration <= secondsToMilliseconds(springDefaults.maxDuration), 'Spring duration must be 10 seconds or less');
  const ratio = clamp(springDefaults.minDamping, springDefaults.maxDamping, 1 - bounce);
  const dur = clamp(springDefaults.minDuration, springDefaults.maxDuration, millisecondsToSeconds(duration));
  if (ratio < 1) {
    envelope = (f) => {
      const decay = f * ratio;
      const delta = decay * dur;
      const a = decay - velocity;
      const b = calcAngularFreq(f, ratio);
      return safeMin - (a / b) * Math.exp(-delta);
    };
    derivative = (f) => {
      const decay = f * ratio;
      const delta = decay * dur;
      const d = delta * velocity + velocity;
      const e = Math.pow(ratio, 2) * Math.pow(f, 2) * dur;
      const g = calcAngularFreq(Math.pow(f, 2), ratio);
      const factor = -envelope(f) + safeMin > 0 ? -1 : 1;
      return (factor * ((d - e) * Math.exp(-delta))) / g;
    };
  } else {
    envelope = (f) => -safeMin + Math.exp(-f * dur) * ((f - velocity) * dur + 1);
    derivative = (f) => Math.exp(-f * dur) * ((velocity - f) * (dur * dur));
  }
  let f = 5 / dur;
  for (let i = 1; i < 12; i++) f = f - envelope(f) / derivative(f);
  const ms = secondsToMilliseconds(dur);
  if (isNaN(f)) return { stiffness: springDefaults.stiffness, damping: springDefaults.damping, duration: ms };
  const stiffness = Math.pow(f, 2) * mass;
  return { stiffness, damping: ratio * 2 * Math.sqrt(mass * stiffness), duration: ms };
}

function getSpringOptions(options: any) {
  let out: any = {
    velocity: springDefaults.velocity,
    stiffness: springDefaults.stiffness,
    damping: springDefaults.damping,
    mass: springDefaults.mass,
    isResolvedFromDuration: false,
    ...options,
  };
  const has = (keys: string[]) => keys.some((k) => options[k] !== undefined);
  if (!has(['stiffness', 'damping', 'mass']) && has(['duration', 'bounce'])) {
    if (options.visualDuration) {
      const root = (2 * Math.PI) / (options.visualDuration * 1.2);
      const stiffness = root * root;
      const damping = 2 * clamp(0.05, 1, 1 - (options.bounce || 0)) * Math.sqrt(stiffness);
      out = { ...out, mass: springDefaults.mass, stiffness, damping };
    } else {
      out = { ...out, ...findSpring(options), mass: springDefaults.mass };
      out.isResolvedFromDuration = true;
    }
  }
  return out;
}

/**
 * A spring generator. `spring(visualDuration, bounce)` returns a generator
 * from 0 to 1 that can be used as a `type` or easing.
 */
export const spring: GeneratorFactory & ((visualDuration?: number, bounce?: number) => KeyframeGenerator<number>) = ((
  optionsOrVisualDuration: GeneratorOptions | number = springDefaults.visualDuration,
  bounce: number = springDefaults.bounce,
) => {
  const options: GeneratorOptions =
    typeof optionsOrVisualDuration !== 'object' ? { visualDuration: optionsOrVisualDuration, keyframes: [0, 1], bounce } : optionsOrVisualDuration;
  let { restSpeed, restDelta } = options;
  const origin = options.keyframes[0];
  const target = options.keyframes[options.keyframes.length - 1];
  const state: GeneratorState<number> = { done: false, value: origin };
  const { stiffness, damping, mass, duration, velocity, isResolvedFromDuration } = getSpringOptions({
    ...options,
    velocity: -millisecondsToSeconds(options.velocity || 0),
  });
  const initialVelocity = velocity || 0;
  const ratio = damping / (2 * Math.sqrt(stiffness * mass));
  const delta0 = target - origin;
  const undamped = millisecondsToSeconds(Math.sqrt(stiffness / mass));
  const granular = Math.abs(delta0) < 5;
  restSpeed ||= granular ? springDefaults.restSpeed.granular : springDefaults.restSpeed.default;
  restDelta ||= granular ? springDefaults.restDelta.granular : springDefaults.restDelta.default;
  let resolve: (t: number) => number;
  if (ratio < 1) {
    const angular = calcAngularFreq(undamped, ratio);
    resolve = (t) => {
      const env = Math.exp(-ratio * undamped * t);
      return target - env * (((initialVelocity + ratio * undamped * delta0) / angular) * Math.sin(angular * t) + delta0 * Math.cos(angular * t));
    };
  } else if (ratio === 1) {
    resolve = (t) => target - Math.exp(-undamped * t) * (delta0 + (initialVelocity + undamped * delta0) * t);
  } else {
    const damped = undamped * Math.sqrt(ratio * ratio - 1);
    resolve = (t) => {
      const env = Math.exp(-ratio * undamped * t);
      const ft = Math.min(damped * t, 300);
      return target - (env * ((initialVelocity + ratio * undamped * delta0) * Math.sinh(ft) + damped * delta0 * Math.cosh(ft))) / damped;
    };
  }
  const generator: KeyframeGenerator<number> = {
    calculatedDuration: isResolvedFromDuration ? duration || null : null,
    next(t) {
      const current = resolve(t);
      if (!isResolvedFromDuration) {
        let v = t === 0 ? initialVelocity : 0;
        if (ratio < 1) v = t === 0 ? secondsToMilliseconds(initialVelocity) : calcGeneratorVelocity(resolve, t, current);
        state.done = Math.abs(v) <= restSpeed! && Math.abs(target - current) <= restDelta!;
      } else {
        state.done = t >= duration;
      }
      state.value = state.done ? target : current;
      return state;
    },
    toString() {
      const d = Math.min(calcGeneratorDuration(generator), maxGeneratorDuration);
      return d + 'ms ' + generateLinearEasing((p) => generator.next(d * p).value, d, 30);
    },
  };
  return generator;
}) as any;

spring.applyToOptions = (options: any) => {
  const g = createGeneratorEasing(options, 100, spring);
  options.ease = g.ease;
  options.duration = secondsToMilliseconds(g.duration);
  options.type = 'keyframes';
  return options;
};

/** A decay animation (momentum), springing back into `min`/`max` when it crosses them. */
export const inertia: GeneratorFactory = ({
  keyframes: frames,
  velocity = 0,
  power = 0.8,
  timeConstant = 325,
  bounceDamping = 10,
  bounceStiffness = 500,
  modifyTarget,
  min,
  max,
  restDelta = 0.5,
  restSpeed,
}) => {
  const origin = frames[0];
  const state: GeneratorState<number> = { done: false, value: origin };
  const outOfBounds = (v: number): boolean => (min !== undefined && v < min) || (max !== undefined && v > max);
  const nearestBoundary = (v: number): number | undefined => {
    if (min === undefined) return max;
    if (max === undefined) return min;
    return Math.abs(min - v) < Math.abs(max - v) ? min : max;
  };
  let amplitude = power * velocity;
  const ideal = origin + amplitude;
  const target = modifyTarget === undefined ? ideal : modifyTarget(ideal);
  if (target !== ideal) amplitude = target - origin;
  const calcDelta = (t: number): number => -amplitude * Math.exp(-t / timeConstant);
  const calcLatest = (t: number): number => target + calcDelta(t);
  const applyFriction = (t: number): void => {
    const d = calcDelta(t);
    const latest = calcLatest(t);
    state.done = Math.abs(d) <= restDelta;
    state.value = state.done ? target : latest;
  };
  let timeReachedBoundary: number | undefined;
  let bounceSpring: KeyframeGenerator<number> | undefined;
  const checkCatchBoundary = (t: number): void => {
    if (!outOfBounds(state.value)) return;
    timeReachedBoundary = t;
    bounceSpring = spring({
      keyframes: [state.value, nearestBoundary(state.value)],
      velocity: calcGeneratorVelocity(calcLatest, t, state.value),
      damping: bounceDamping,
      stiffness: bounceStiffness,
      restDelta,
      restSpeed,
    });
  };
  checkCatchBoundary(0);
  return {
    calculatedDuration: null,
    next(t) {
      let updated = false;
      if (!bounceSpring && timeReachedBoundary === undefined) {
        updated = true;
        applyFriction(t);
        checkCatchBoundary(t);
      }
      if (timeReachedBoundary !== undefined && t >= timeReachedBoundary) return bounceSpring!.next(t - timeReachedBoundary);
      if (!updated) applyFriction(t);
      return state;
    },
  };
};

export const isGenerator = (type: unknown): type is GeneratorFactory => typeof type === 'function' && 'applyToOptions' in type;

const transitionTypeMap: Record<string, GeneratorFactory> = { decay: inertia, inertia, tween: keyframes, keyframes, spring };

export function replaceTransitionType(t: any): void {
  if (typeof t.type === 'string') t.type = transitionTypeMap[t.type];
}
