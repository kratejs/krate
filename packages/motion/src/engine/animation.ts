// Animation drivers. A JSAnimation samples a generator on the frame loop and
// writes the motion value every frame; a NativeAnimation runs opacity,
// transform, filter and clip-path on the compositor through the Web
// Animations API (springs become a linear() easing). animateMotionValue
// picks one for a value from its transition. Ported from motion-dom and
// framer-motion (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

import { backInOut, circInOut, anticipate, isBezierDefinition, type Easing } from './easing.js';
import { cancelFrame, frame, frameData, time } from './frameloop.js';
import {
  calcGeneratorDuration,
  generateLinearEasing,
  inertia,
  isGenerator,
  keyframes as keyframesGenerator,
  replaceTransitionType,
  type GeneratorFactory,
  type KeyframeGenerator,
} from './generators.js';
import type { AnimationPlaybackControls, MotionValue } from './motion-value.js';
import { camelToDash, isCSSVar, positionalKeys, setStyle, transformProps } from './render.js';
import { analyseComplexValue, complex, findDimensionValueType, getAnimatableNone, mix, number, px } from './values.js';
import { clamp, isNumericalString, isZeroValueString, memo, millisecondsToSeconds, MotionGlobalConfig, noop, pipe, secondsToMilliseconds, warnOnce } from './utils.js';

export type AnimationGeneratorType = GeneratorFactory | 'decay' | 'spring' | 'keyframes' | 'tween' | 'inertia';

export interface Transition {
  type?: AnimationGeneratorType | false;
  duration?: number;
  delay?: number;
  ease?: any;
  times?: number[];
  repeat?: number;
  repeatType?: 'loop' | 'reverse' | 'mirror';
  repeatDelay?: number;
  stiffness?: number;
  damping?: number;
  mass?: number;
  bounce?: number;
  visualDuration?: number;
  restDelta?: number;
  restSpeed?: number;
  velocity?: number;
  power?: number;
  timeConstant?: number;
  bounceDamping?: number;
  bounceStiffness?: number;
  modifyTarget?: (v: number) => number;
  min?: number;
  max?: number;
  from?: any;
  when?: false | 'beforeChildren' | 'afterChildren';
  delayChildren?: number | ((i: number, total: number) => number);
  staggerChildren?: number;
  staggerDirection?: number;
  elapsed?: number;
  inherit?: boolean;
  onUpdate?: (v: any) => void;
  onComplete?: () => void;
  onPlay?: () => void;
  onStop?: () => void;
  default?: Transition;
  [key: string]: any;
}

export interface AnimationOptions extends Transition {
  keyframes: any[];
  name?: string;
  motionValue?: MotionValue;
  element?: any;
  autoplay?: boolean;
  startTime?: number;
  finalKeyframe?: any;
  driver?: Driver;
  isSync?: boolean;
  allowFlatten?: boolean;
  onCancel?: () => void;
}

export interface Driver {
  start(keepAlive?: boolean): void;
  stop(): void;
  now(): number;
}

export const frameloopDriver = (update: (t: number) => void): Driver => {
  const pass = ({ timestamp }: { timestamp: number }): void => update(timestamp);
  return {
    start: (keepAlive = true) => {
      frame.update(pass, keepAlive);
    },
    stop: () => cancelFrame(pass),
    now: () => (frameData.isProcessing ? frameData.timestamp : time.now()),
  };
};

class WithPromise {
  protected _finished!: Promise<void>;
  protected resolve!: () => void;
  constructor() {
    this.updateFinished();
  }
  get finished(): Promise<void> {
    return this._finished;
  }
  updateFinished(): void {
    this._finished = new Promise((r) => {
      this.resolve = r;
    });
  }
  notifyFinished(): void {
    this.resolve();
  }
  then(onResolve: () => void, onReject?: () => void): Promise<void> {
    return this.finished.then(onResolve, onReject);
  }
}

const isNotNull = (v: unknown): boolean => v !== null;

export function getFinalKeyframe(frames: any[], { repeat, repeatType = 'loop' }: Transition, finalKeyframe?: any, speed = 1): any {
  const resolved = frames.filter(isNotNull);
  const useFirst = speed < 0 || (repeat && repeatType !== 'loop' && repeat % 2 === 1);
  const index = useFirst ? 0 : resolved.length - 1;
  return !index || finalKeyframe === undefined ? resolved[index] : finalKeyframe;
}

/** Drives a generator on the frame loop with full playback controls. */
export class JSAnimation extends WithPromise implements AnimationPlaybackControls {
  state = 'idle';
  startTime: number | null = null;
  isStopped = false;
  currentTime = 0;
  holdTime: number | null = null;
  playbackSpeed = 1;
  options: AnimationOptions;
  driver?: Driver;
  generator!: KeyframeGenerator<any>;
  mirroredGenerator?: KeyframeGenerator<any>;
  mixKeyframes?: (v: number) => any;
  calculatedDuration!: number;
  resolvedDuration!: number;
  totalDuration!: number;

  constructor(options: AnimationOptions) {
    super();
    this.options = options;
    this.initAnimation();
    this.play();
    if (options.autoplay === false) this.pause();
  }

  stop = (): void => {
    const { motionValue } = this.options;
    if (motionValue && motionValue.updatedAt !== time.now()) this.tick(time.now());
    this.isStopped = true;
    if (this.state === 'idle') return;
    this.teardown();
    this.options.onStop?.();
  };

  initAnimation(): void {
    const { options } = this;
    replaceTransitionType(options);
    const { type = keyframesGenerator, repeat = 0, repeatDelay = 0, repeatType, velocity = 0 } = options as any;
    let { keyframes } = options;
    const factory: GeneratorFactory = type || keyframesGenerator;
    if (factory !== keyframesGenerator && typeof keyframes[0] !== 'number') {
      this.mixKeyframes = pipe((p: number) => p / 100, mix(keyframes[0], keyframes[1]));
      keyframes = [0, 100];
    }
    const generator = factory({ ...options, keyframes });
    if (repeatType === 'mirror') {
      this.mirroredGenerator = factory({ ...options, keyframes: [...keyframes].reverse(), velocity: -velocity });
    }
    if (generator.calculatedDuration === null) generator.calculatedDuration = calcGeneratorDuration(generator);
    const { calculatedDuration } = generator;
    this.calculatedDuration = calculatedDuration as number;
    this.resolvedDuration = this.calculatedDuration + repeatDelay;
    this.totalDuration = this.resolvedDuration * (repeat + 1) - repeatDelay;
    this.generator = generator;
  }

  updateTime(timestamp: number): void {
    const t = Math.round(timestamp - (this.startTime as number)) * this.playbackSpeed;
    this.currentTime = this.holdTime !== null ? this.holdTime : t;
  }

  tick(timestamp: number, sample = false): { done: boolean; value: any } {
    const { generator, totalDuration, mixKeyframes, mirroredGenerator, resolvedDuration, calculatedDuration } = this;
    if (this.startTime === null) return generator.next(0);
    const { delay = 0, keyframes, repeat, repeatType, repeatDelay, type, onUpdate, finalKeyframe } = this.options;
    if (this.speed > 0) this.startTime = Math.min(this.startTime, timestamp);
    else if (this.speed < 0) this.startTime = Math.min(timestamp - totalDuration / this.speed, this.startTime);
    if (sample) this.currentTime = timestamp;
    else this.updateTime(timestamp);
    const withoutDelay = this.currentTime - delay * (this.playbackSpeed >= 0 ? 1 : -1);
    const inDelay = this.playbackSpeed >= 0 ? withoutDelay < 0 : withoutDelay > totalDuration;
    this.currentTime = Math.max(withoutDelay, 0);
    if (this.state === 'finished' && this.holdTime === null) this.currentTime = totalDuration;
    let elapsed = this.currentTime;
    let gen = generator;
    if (repeat) {
      const p = Math.min(this.currentTime, totalDuration) / resolvedDuration;
      let iteration = Math.floor(p);
      let iterProgress = p % 1;
      if (!iterProgress && p >= 1) iterProgress = 1;
      if (iterProgress === 1) iteration--;
      iteration = Math.min(iteration, repeat + 1);
      if (iteration % 2) {
        if (repeatType === 'reverse') {
          iterProgress = 1 - iterProgress;
          if (repeatDelay) iterProgress -= repeatDelay / resolvedDuration;
        } else if (repeatType === 'mirror') {
          gen = mirroredGenerator!;
        }
      }
      elapsed = clamp(0, 1, iterProgress) * resolvedDuration;
    }
    const state = inDelay ? { done: false, value: keyframes[0] } : gen.next(elapsed);
    if (mixKeyframes) state.value = mixKeyframes(state.value);
    let { done } = state;
    if (!inDelay && calculatedDuration !== null) {
      done = this.playbackSpeed >= 0 ? this.currentTime >= totalDuration : this.currentTime <= 0;
    }
    const finished = this.holdTime === null && (this.state === 'finished' || (this.state === 'running' && done));
    if (finished && type !== inertia) state.value = getFinalKeyframe(keyframes, this.options, finalKeyframe, this.speed);
    if (onUpdate) onUpdate(state.value);
    if (finished) this.finish();
    return state;
  }

  get duration(): number {
    return millisecondsToSeconds(this.calculatedDuration);
  }
  get iterationDuration(): number {
    return this.duration + millisecondsToSeconds(this.options.delay || 0);
  }
  get time(): number {
    return millisecondsToSeconds(this.currentTime);
  }
  set time(t: number) {
    t = secondsToMilliseconds(t);
    this.currentTime = t;
    if (this.startTime === null || this.holdTime !== null || this.playbackSpeed === 0) this.holdTime = t;
    else if (this.driver) this.startTime = this.driver.now() - t / this.playbackSpeed;
    this.driver?.start(false);
  }
  get speed(): number {
    return this.playbackSpeed;
  }
  set speed(s: number) {
    this.updateTime(time.now());
    const changed = this.playbackSpeed !== s;
    this.playbackSpeed = s;
    if (changed) this.time = millisecondsToSeconds(this.currentTime);
  }

  play(): void {
    if (this.isStopped) return;
    const { driver = frameloopDriver, startTime } = this.options as any;
    if (!this.driver) this.driver = driver((t: number) => this.tick(t));
    this.options.onPlay?.();
    const now = this.driver!.now();
    if (this.state === 'finished') {
      this.updateFinished();
      this.startTime = now;
    } else if (this.holdTime !== null) {
      this.startTime = now - this.holdTime;
    } else if (!this.startTime) {
      this.startTime = startTime ?? now;
    }
    if (this.state === 'finished' && this.speed < 0) (this.startTime as number) += this.calculatedDuration;
    this.holdTime = null;
    this.state = 'running';
    this.driver!.start();
  }

  pause(): void {
    this.state = 'paused';
    this.updateTime(time.now());
    this.holdTime = this.currentTime;
  }

  complete(): void {
    if (this.state !== 'running') this.play();
    this.state = 'finished';
    this.holdTime = null;
  }

  finish(): void {
    this.notifyFinished();
    this.teardown();
    this.state = 'finished';
    this.options.onComplete?.();
  }

  cancel(): void {
    this.holdTime = null;
    this.startTime = 0;
    this.tick(0);
    this.teardown();
    this.options.onCancel?.();
  }

  teardown(): void {
    this.state = 'idle';
    if (this.driver) {
      this.driver.stop();
      this.driver = undefined;
    }
    this.startTime = this.holdTime = null;
  }

  sample(t: number): { done: boolean; value: any } {
    this.startTime = 0;
    return this.tick(t, true);
  }

  attachTimeline(timeline: { observe: (a: any) => () => void }): () => void {
    if (this.options.allowFlatten) {
      this.options.type = 'keyframes';
      this.options.ease = 'linear';
      this.initAnimation();
    }
    this.driver?.stop();
    return timeline.observe(this);
  }
}

/** Animates a plain value (legacy `animateValue`). */
export function animateValue(options: AnimationOptions): JSAnimation {
  return new JSAnimation(options);
}

// WAAPI

export const supportsWaapi = memo(() => typeof Element !== 'undefined' && Object.hasOwnProperty.call(Element.prototype, 'animate'));

export const supportsLinearEasing = memo(() => {
  try {
    document.createElement('div').animate({ opacity: 0 }, { easing: 'linear(0, 1)' });
  } catch {
    return false;
  }
  return true;
});

export const supportsScrollTimeline = memo(() => typeof window !== 'undefined' && (window as any).ScrollTimeline !== undefined);

const cubicBezierAsString = ([a, b, c, d]: readonly number[]): string => `cubic-bezier(${a}, ${b}, ${c}, ${d})`;

const supportedWaapiEasing: Record<string, string> = {
  linear: 'linear',
  ease: 'ease',
  easeIn: 'ease-in',
  easeOut: 'ease-out',
  easeInOut: 'ease-in-out',
  circIn: cubicBezierAsString([0, 0.65, 0.55, 1]),
  circOut: cubicBezierAsString([0.55, 0, 1, 0.45]),
  backIn: cubicBezierAsString([0.31, 0.01, 0.66, -0.59]),
  backOut: cubicBezierAsString([0.33, 1.53, 0.69, 0.99]),
};

export function mapEasingToNativeEasing(easing: any, duration: number): any {
  if (!easing) return undefined;
  if (typeof easing === 'function') return supportsLinearEasing() ? generateLinearEasing(easing as Easing, duration) : 'ease-out';
  if (isBezierDefinition(easing)) return cubicBezierAsString(easing);
  if (Array.isArray(easing)) return easing.map((e) => mapEasingToNativeEasing(e, duration) || supportedWaapiEasing.easeOut);
  return supportedWaapiEasing[easing];
}

const unsupportedEasing: Record<string, Easing> = { anticipate, backInOut, circInOut };

function startWaapiAnimation(el: Element, name: string, frames: any[], { delay = 0, duration = 300, repeat = 0, repeatType = 'loop', ease = 'easeOut', times }: any = {}): Animation {
  const keyframeOptions: Record<string, any> = { [name]: frames };
  if (times) keyframeOptions.offset = times;
  const easing = mapEasingToNativeEasing(ease, duration);
  if (Array.isArray(easing)) keyframeOptions.easing = easing;
  return el.animate(keyframeOptions as any, {
    delay,
    duration,
    easing: !Array.isArray(easing) ? easing : 'linear',
    fill: 'both',
    iterations: repeat + 1,
    direction: repeatType === 'reverse' ? 'alternate' : 'normal',
  });
}

function applyGeneratorOptions({ type, ...options }: any): any {
  if (isGenerator(type) && supportsLinearEasing()) return type.applyToOptions!(options);
  options.duration ??= 300;
  options.ease ??= 'easeOut';
  return options;
}

/** Runs a value on the browser's animation engine (compositor for opacity/transform). */
export class NativeAnimation extends WithPromise implements AnimationPlaybackControls {
  animation!: Animation;
  finishedTime: number | null = null;
  isStopped = false;
  options!: AnimationOptions;

  constructor(options: AnimationOptions) {
    super();
    if (typeof options.ease === 'string' && options.ease in unsupportedEasing) options.ease = unsupportedEasing[options.ease];
    replaceTransitionType(options);
    this.options = options;
    const { element, name, keyframes, finalKeyframe, onComplete } = options;
    const transition = applyGeneratorOptions(options);
    this.animation = startWaapiAnimation(element, camelToDash(name!), keyframes, transition);
    if (transition.autoplay === false) this.animation.pause();
    if (options.startTime) this.animation.startTime = options.startTime;
    this.animation.onfinish = () => {
      this.finishedTime = this.time;
      const keyframe = getFinalKeyframe(keyframes, this.options, finalKeyframe, this.speed);
      this.updateMotionValue(keyframe);
      setStyle(element, name!, keyframe);
      this.animation.cancel();
      onComplete?.();
      this.notifyFinished();
    };
  }

  /** Writes the value back to the motion value; without one, samples the animation for value and velocity. */
  updateMotionValue(value?: any): void {
    const { motionValue, onUpdate: _u, onComplete: _c, element: _e, ...options } = this.options;
    if (!motionValue) return;
    if (value !== undefined) {
      motionValue.set(value);
      return;
    }
    const sampler = new JSAnimation({ ...options, autoplay: false } as AnimationOptions);
    const t = secondsToMilliseconds(this.finishedTime ?? this.time);
    motionValue.setWithVelocity(sampler.sample(t - 10).value, sampler.sample(t).value, 10);
    sampler.stop();
  }

  play(): void {
    if (this.isStopped) return;
    this.animation.play();
    if (this.state === 'finished') this.updateFinished();
  }
  pause(): void {
    this.animation.pause();
  }
  complete(): void {
    this.animation.finish?.();
  }
  cancel(): void {
    try {
      this.animation.cancel();
    } catch {}
  }
  stop = (): void => {
    if (this.isStopped) return;
    this.isStopped = true;
    const { state } = this;
    if (state === 'idle' || state === 'finished') return;
    this.updateMotionValue();
    this.cancel();
  };
  get duration(): number {
    const d = this.animation.effect?.getComputedTiming?.().duration || 0;
    return millisecondsToSeconds(Number(d));
  }
  get iterationDuration(): number {
    return this.duration + millisecondsToSeconds(this.options.delay || 0);
  }
  get time(): number {
    return millisecondsToSeconds(Number(this.animation.currentTime) || 0);
  }
  set time(t: number) {
    this.finishedTime = null;
    this.animation.currentTime = secondsToMilliseconds(t);
  }
  get speed(): number {
    return this.animation.playbackRate;
  }
  set speed(s: number) {
    if (s < 0) this.finishedTime = null;
    this.animation.playbackRate = s;
  }
  get state(): string {
    return this.finishedTime !== null ? 'finished' : this.animation.playState;
  }
  get startTime(): number {
    return Number(this.animation.startTime);
  }
  set startTime(t: number) {
    this.animation.startTime = t;
  }
  attachTimeline({ timeline, observe }: { timeline?: any; observe: (a: any) => () => void }): () => void {
    if (this.options.allowFlatten) this.animation.effect?.updateTiming({ easing: 'linear' });
    this.animation.onfinish = null;
    if (timeline && supportsScrollTimeline()) {
      (this.animation as any).timeline = timeline;
      return noop as () => void;
    }
    return observe(this);
  }
}

/** Values the compositor can animate without layout or paint. */
export const acceleratedValues = new Set(['opacity', 'clipPath', 'filter', 'transform']);

export function supportsBrowserAnimation(options: AnimationOptions): boolean {
  const { motionValue, name, repeatDelay, repeatType, damping, type } = options;
  const owner = motionValue?.owner;
  const subject = owner?.current;
  if (typeof HTMLElement === 'undefined' || !(subject instanceof HTMLElement)) return false;
  const props = owner.getProps ? owner.getProps() : {};
  return (
    supportsWaapi() &&
    !!name &&
    acceleratedValues.has(name) &&
    (name !== 'transform' || !props.transformTemplate) &&
    !props.onUpdate &&
    !repeatDelay &&
    repeatType !== 'mirror' &&
    damping !== 0 &&
    type !== 'inertia' &&
    type !== inertia
  );
}

/** A group of animations controlled together (the result of animate() on several values). */
export class GroupAnimation implements AnimationPlaybackControls {
  animations: AnimationPlaybackControls[];
  constructor(animations: Array<AnimationPlaybackControls | undefined>) {
    this.animations = animations.filter(Boolean) as AnimationPlaybackControls[];
  }
  stop = (): void => this.runAll('stop');
  get finished(): Promise<any> {
    return Promise.all(this.animations.map((a) => a.finished));
  }
  getAll<K extends keyof AnimationPlaybackControls>(k: K): any {
    return this.animations[0]?.[k];
  }
  setAll(k: 'time' | 'speed', v: number): void {
    for (const a of this.animations) a[k] = v;
  }
  attachTimeline(timeline: any): () => void {
    const subs = this.animations.map((a) => a.attachTimeline?.(timeline));
    return () => {
      subs.forEach((cancel, i) => {
        if (cancel) cancel();
        this.animations[i].stop();
      });
    };
  }
  get time(): number {
    return this.getAll('time');
  }
  set time(t: number) {
    this.setAll('time', t);
  }
  get speed(): number {
    return this.getAll('speed');
  }
  set speed(s: number) {
    this.setAll('speed', s);
  }
  get state(): string {
    return this.getAll('state');
  }
  get startTime(): number | null {
    return this.getAll('startTime');
  }
  get duration(): number {
    return getMax(this.animations, 'duration');
  }
  get iterationDuration(): number {
    return getMax(this.animations, 'iterationDuration');
  }
  runAll(m: 'play' | 'pause' | 'cancel' | 'complete' | 'stop'): void {
    for (const a of this.animations) a[m]();
  }
  play(): void {
    this.runAll('play');
  }
  pause(): void {
    this.runAll('pause');
  }
  cancel(): void {
    this.runAll('cancel');
  }
  complete(): void {
    this.runAll('complete');
  }
  then(onResolve: () => void, _onReject?: () => void): Promise<void> {
    return this.finished.finally(onResolve).then(() => {});
  }
}

function getMax(animations: AnimationPlaybackControls[], prop: 'duration' | 'iterationDuration'): number {
  let max = 0;
  for (const a of animations) {
    const v = a[prop];
    if (v !== null && v !== undefined && v > max) max = v;
  }
  return max;
}

// Transition resolution

const underDampedSpring: Transition = { type: 'spring', stiffness: 500, damping: 25, restSpeed: 10 };
const criticallyDampedSpring = (target: unknown): Transition => ({
  type: 'spring',
  stiffness: 550,
  damping: target === 0 ? 2 * Math.sqrt(550) : 30,
  restSpeed: 10,
});
const keyframesTransition: Transition = { type: 'keyframes', duration: 0.8 };
const defaultEase: Transition = { type: 'keyframes', ease: [0.25, 0.1, 0.35, 1], duration: 0.3 };

/** Motion's default transition for a value: springs for transforms, a short ease otherwise. */
export function getDefaultTransition(key: string, { keyframes }: { keyframes: any[] }): Transition {
  if (keyframes.length > 2) return keyframesTransition;
  if (transformProps.has(key)) return key.startsWith('scale') ? criticallyDampedSpring(keyframes[1]) : underDampedSpring;
  return defaultEase;
}

/** True when a transition sets anything besides orchestration options. */
export function isTransitionDefined({
  when: _w,
  delay: _d,
  delayChildren: _dc,
  staggerChildren: _sc,
  staggerDirection: _sd,
  repeat: _r,
  repeatType: _rt,
  repeatDelay: _rd,
  from: _f,
  elapsed: _e,
  ...rest
}: Transition): boolean {
  return !!Object.keys(rest).length;
}

export function getValueTransition(transition: any, key: string): Transition {
  return transition?.[key] ?? transition?.['default'] ?? transition;
}

export const isAnimatable = (value: any, name?: string): boolean => {
  if (name === 'zIndex') return false;
  if (typeof value === 'number' || Array.isArray(value)) return true;
  return typeof value === 'string' && (complex.test(value) || value === '0') && !value.startsWith('url(');
};

function canAnimate(frames: any[], name?: string, type?: any, velocity?: number): boolean {
  const origin = frames[0];
  if (origin === null) return false;
  if (name === 'display' || name === 'visibility') return true;
  const target = frames[frames.length - 1];
  const a = isAnimatable(origin, name);
  const b = isAnimatable(target, name);
  warnOnce(a === b, `You are trying to animate ${name} from "${origin}" to "${target}". "${a ? target : origin}" is not an animatable value.`);
  if (!a || !b) return false;
  const changed = frames.length === 1 || frames.some((f) => f !== origin);
  return changed || ((type === 'spring' || isGenerator(type)) && !!velocity);
}

const isNone = (v: any): boolean => (typeof v === 'number' ? v === 0 : v !== null ? v === 'none' || v === '0' || isZeroValueString(v) : true);
const invalidTemplates = new Set(['auto', 'none', '0']);

function makeNoneKeyframesAnimatable(frames: any[], indexes: number[], name?: string): void {
  let template: any;
  for (let i = 0; i < frames.length && !template; i++) {
    const f = frames[i];
    if (typeof f === 'string' && !invalidTemplates.has(f) && analyseComplexValue(f).values.length) template = f;
  }
  if (template && name) for (const i of indexes) frames[i] = getAnimatableNone(name, template);
}

const cssVarRegex = /^var\(--(?:([\w-]+)|([\w-]+), ?([a-zA-Z\d ()%#.,-]+))\)/u;

/** Resolves `var(--x, fallback)` against an element's computed style. */
export function getVariableValue(current: string, el: Element, depth = 1): any {
  if (depth > 4) return undefined;
  const m = cssVarRegex.exec(current);
  if (!m) return undefined;
  const [, t1, t2, fallback] = m;
  const resolved = getComputedStyle(el).getPropertyValue(`--${t1 ?? t2}`);
  if (resolved) {
    const trimmed = resolved.trim();
    return isNumericalString(trimmed) ? parseFloat(trimmed) : trimmed;
  }
  return typeof fallback === 'string' && fallback.startsWith('var(--') ? getVariableValue(fallback, el, depth + 1) : fallback;
}

const isNumOrPx = (t: unknown): boolean => t === number || t === px;

// The length a width/height/top/left style must have to render the element
// as it is now (border-box widths include padding and border).
function measurePositional(el: HTMLElement, name: string): number {
  const cs = getComputedStyle(el);
  const r = el.getBoundingClientRect();
  const f = (v: string): number => parseFloat(v || '0');
  const borderBox = cs.boxSizing === 'border-box';
  switch (name) {
    case 'width':
      return borderBox ? r.width : r.width - f(cs.paddingLeft) - f(cs.paddingRight) - f(cs.borderLeftWidth) - f(cs.borderRightWidth);
    case 'height':
      return borderBox ? r.height : r.height - f(cs.paddingTop) - f(cs.paddingBottom) - f(cs.borderTopWidth) - f(cs.borderBottomWidth);
    case 'top':
      return f(cs.top);
    case 'left':
      return f(cs.left);
    case 'bottom':
      return f(cs.bottom);
    case 'right':
      return f(cs.right);
  }
  return 0;
}

/**
 * Fills null keyframes (read from the value or element), CSS variables and
 * "none" values, and converts between units of width/height/top/left (for
 * instance `height: "auto"`) by measuring the element.
 */
export function resolveKeyframes(frames: any[], name: string | undefined, value: MotionValue | undefined, element: any): { keyframes: any[]; finalKeyframe?: any } {
  const out = [...frames];
  let finalKeyframe: any;
  if (out[0] === null) {
    const current = value?.get();
    const last = out[out.length - 1];
    if (current !== undefined) out[0] = current;
    else if (element && name && element.readValue) {
      const read = element.readValue(name, last);
      if (read !== undefined && read !== null) out[0] = read;
    }
    if (out[0] === undefined) out[0] = last;
    if (value && current === undefined) value.set(out[0]);
  }
  for (let i = 1; i < out.length; i++) out[i] ??= out[i - 1];
  const el: HTMLElement | undefined = element?.current;
  if (el && typeof el.getBoundingClientRect === 'function') {
    for (let i = 0; i < out.length; i++) {
      let f = out[i];
      if (typeof f === 'string') {
        f = f.trim();
        if (f.startsWith('var(--')) {
          const resolved = getVariableValue(f, el);
          if (resolved !== undefined) out[i] = resolved;
          if (i === out.length - 1) finalKeyframe = f;
        }
      }
    }
  }
  const noneIdx: number[] = [];
  for (let i = 0; i < out.length; i++) if (out[i] === null || isNone(out[i])) noneIdx.push(i);
  if (noneIdx.length) makeNoneKeyframesAnimatable(out, noneIdx, name);
  if (el && name && positionalKeys.has(name) && !transformProps.has(name) && out.length === 2) {
    const [origin, target] = out;
    const ot = findDimensionValueType(origin);
    const tt = findDimensionValueType(target);
    if (ot !== tt) {
      if (isNumOrPx(ot) && isNumOrPx(tt)) {
        for (let i = 0; i < out.length; i++) if (typeof out[i] === 'string') out[i] = parseFloat(out[i]);
      } else if (el instanceof HTMLElement) {
        // Measure: origin as rendered now, target by applying it for a moment.
        const prev = el.style.getPropertyValue(camelToDash(name));
        const scrollY = name === 'height' && typeof window !== 'undefined' ? window.pageYOffset : undefined;
        out[0] = measurePositional(el, name);
        el.style.setProperty(camelToDash(name), typeof target === 'number' ? target + 'px' : String(target));
        const measured = measurePositional(el, name);
        el.style.setProperty(camelToDash(name), prev);
        if (finalKeyframe === undefined && target !== null) finalKeyframe = target;
        out[1] = measured;
        if (scrollY !== undefined) window.scrollTo(0, scrollY);
      }
    }
  }
  return { keyframes: out, finalKeyframe };
}

/** The start function MotionValue.start() runs for one value of a transition. */
export const animateMotionValue =
  (name: string, value: MotionValue, target: any, transition: Transition = {}, element?: any) =>
  (onComplete: () => void): AnimationPlaybackControls | undefined => {
    const valueTransition: Transition = getValueTransition(transition, name) || {};
    const delay = valueTransition.delay || transition.delay || 0;
    let { elapsed = 0 } = transition;
    elapsed = elapsed - secondsToMilliseconds(delay);
    const options: AnimationOptions = {
      keyframes: Array.isArray(target) ? target : [null, target],
      ease: 'easeOut',
      velocity: value.getVelocity(),
      ...valueTransition,
      delay: -elapsed,
      onUpdate: (v: any) => {
        value.set(v);
        if (valueTransition.onUpdate) valueTransition.onUpdate(v);
      },
      onComplete: () => {
        onComplete();
        if (valueTransition.onComplete) valueTransition.onComplete();
      },
      name,
      motionValue: value,
      element,
    };
    if (!isTransitionDefined(valueTransition)) Object.assign(options, getDefaultTransition(name, options));
    if (options.duration) options.duration = secondsToMilliseconds(options.duration);
    if (options.repeatDelay) options.repeatDelay = secondsToMilliseconds(options.repeatDelay);
    if (options.from !== undefined) options.keyframes[0] = options.from;
    let skip = false;
    if ((options.type as unknown) === false || (options.duration === 0 && !options.repeatDelay)) {
      options.duration = 0;
      options.type = 'keyframes';
      if (options.delay === 0) skip = true;
    }
    if (MotionGlobalConfig.instantAnimations || MotionGlobalConfig.skipAnimations) {
      skip = true;
      options.duration = 0;
      options.type = 'keyframes';
      options.delay = 0;
    }
    options.allowFlatten = !valueTransition.type && !valueTransition.ease;
    if (skip && value.get() !== undefined) {
      const final = getFinalKeyframe(options.keyframes, valueTransition);
      if (final !== undefined) {
        frame.update(() => {
          options.onUpdate!(final);
          options.onComplete!();
        });
        return undefined;
      }
    }
    return startAnimation(options);
  };

/** Resolves keyframes and starts a JS or WAAPI animation for one value. */
export function startAnimation(input: AnimationOptions): AnimationPlaybackControls {
  const { keyframes: resolved, finalKeyframe } = resolveKeyframes(input.keyframes, input.name, input.motionValue, input.element);
  const options: AnimationOptions = { finalKeyframe, ...input, keyframes: resolved };
  if (!canAnimate(resolved, options.name, options.type, options.velocity)) {
    if (MotionGlobalConfig.instantAnimations || !options.delay) options.onUpdate?.(getFinalKeyframe(resolved, options, finalKeyframe));
    resolved[0] = resolved[resolved.length - 1];
    options.duration = 0;
    options.type = 'keyframes';
    options.repeat = 0;
  }
  if (!options.isSync && supportsBrowserAnimation(options)) {
    return new NativeAnimation({ ...options, element: options.motionValue!.owner.current });
  }
  return new JSAnimation(options);
}

export { isCSSVar };
