// animate(): motion values, plain values, elements, selectors, objects and
// timelines (sequences with `at`), with playback controls; stagger();
// animation controls for the `animate` prop. Ported from framer-motion and
// motion-dom (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

import { animateMotionValue, GroupAnimation, getValueTransition as rootValueTransition, type Transition } from './animation.js';
import { easingDefinitionToFunction, getEasingForSegment } from './easing.js';
import { createGeneratorEasing, defaultOffset, fillOffset, isGenerator, spring } from './generators.js';
import { resolveElements, type ElementOrSelector } from './gestures.js';
import { isMotionValue, motionValue, type AnimationPlaybackControls, type MotionValue } from './motion-value.js';
import { animateTarget, animateVisualElement, MotionNode, nodeStore, setTarget, type AnimationControlsLike } from './node.js';
import { mixNumber, progress, removeItem, secondsToMilliseconds } from './utils.js';

export interface AnimationScope<T = any> {
  readonly current: T;
  animations: AnimationPlaybackControls[];
}

export type DOMKeyframesDefinition = Record<string, any>;
export type AnimationSequence = Array<any>;

const isDOMKeyframes = (k: unknown): k is DOMKeyframesDefinition => typeof k === 'object' && k !== null && !Array.isArray(k);

function createNodeFor(subject: any): MotionNode {
  if (typeof Element !== 'undefined' && subject instanceof Element) {
    const node = new MotionNode({ props: {}, svg: subject instanceof SVGElement && subject.tagName.toLowerCase() !== 'svg' });
    node.mount(subject as HTMLElement);
    return node;
  }
  // A plain object (a three.js object, a store): values are written as properties.
  const node = new MotionNode({ props: {} });
  node.readValue = (key: string) => subject[key];
  node.render = () => {
    for (const key in node.latestValues) subject[key] = node.latestValues[key];
  };
  (node as any).current = subject;
  nodeStore.set(subject, node);
  return node;
}

function animateSingleValue(value: any, keyframes: any, options?: Transition): AnimationPlaybackControls | undefined {
  const mv = isMotionValue(value) ? value : motionValue(value);
  void mv.start(animateMotionValue('', mv, keyframes, options));
  return mv.animation;
}

function resolveSubjects(subject: any, keyframes: any, scope?: AnimationScope, cache?: Record<string, NodeListOf<Element>>): any[] {
  if (typeof subject === 'string' && isDOMKeyframes(keyframes)) return resolveElements(subject, scope, cache);
  if (typeof NodeList !== 'undefined' && subject instanceof NodeList) return Array.from(subject);
  if (Array.isArray(subject)) return subject;
  return [subject];
}

function animateSubject(subject: any, keyframes: any, options?: any, scope?: AnimationScope): AnimationPlaybackControls[] {
  const animations: AnimationPlaybackControls[] = [];
  const single = isMotionValue(subject) || typeof subject === 'number' || (typeof subject === 'string' && !isDOMKeyframes(keyframes));
  if (single) {
    const a = animateSingleValue(subject, isDOMKeyframes(keyframes) ? keyframes.default || keyframes : keyframes, options ? options.default || options : options);
    if (a) animations.push(a);
    return animations;
  }
  const subjects = resolveSubjects(subject, keyframes, scope);
  if (!subjects.length) throw new Error('@krate/motion: animate() found no valid elements.');
  for (let i = 0; i < subjects.length; i++) {
    const s = subjects[i];
    if (s == null) throw new Error("@krate/motion: you're trying to animate null. Ensure selectors find elements and refs are attached.");
    const node = nodeStore.get(s) || createNodeFor(s);
    const transition = { ...options };
    if ('delay' in transition && typeof transition.delay === 'function') transition.delay = transition.delay(i, subjects.length);
    animations.push(...animateTarget(node, { ...keyframes, transition }, {}));
  }
  return animations;
}

// Timelines

interface ValueKeyframe {
  value: any;
  at: number;
  easing?: any;
}

function calcNextTime(current: number, next: number | string, prev: number, labels: Map<string, number>): number {
  if (typeof next === 'number') return next;
  if (next.startsWith('-') || next.startsWith('+')) return Math.max(0, current + parseFloat(next));
  if (next === '<') return prev;
  if (next.startsWith('<')) return Math.max(0, prev + parseFloat(next.slice(1)));
  return labels.get(next) ?? current;
}

function addKeyframes(seq: ValueKeyframe[], keyframes: any[], easing: any, offset: number[], start: number, end: number): void {
  for (let i = 0; i < seq.length; i++) {
    if (seq[i].at > start && seq[i].at < end) {
      removeItem(seq, seq[i]);
      i--;
    }
  }
  for (let i = 0; i < keyframes.length; i++) seq.push({ value: keyframes[i], at: mixNumber(start, end, offset[i]), easing: getEasingForSegment(easing, i) });
}

const compareByTime = (a: ValueKeyframe, b: ValueKeyframe): number => {
  if (a.at === b.at) {
    if (a.value === null) return 1;
    if (b.value === null) return -1;
    return 0;
  }
  return a.at - b.at;
};

/** Converts a timeline into one keyframes animation per subject and value. */
export function createAnimationsFromSequence(
  sequence: AnimationSequence,
  { defaultTransition = {}, ...sequenceTransition }: any = {},
  scope?: AnimationScope,
): Map<any, { keyframes: Record<string, any[]>; transition: Record<string, any> }> {
  const defaultDuration = defaultTransition.duration || 0.3;
  const definitions = new Map<any, { keyframes: Record<string, any[]>; transition: Record<string, any> }>();
  const sequences = new Map<any, Record<string, ValueKeyframe[]>>();
  const cache: Record<string, NodeListOf<Element>> = {};
  const labels = new Map<string, number>();
  let prevTime = 0;
  let currentTime = 0;
  let totalDuration = 0;
  for (const segment of sequence) {
    if (typeof segment === 'string') {
      labels.set(segment, currentTime);
      continue;
    }
    if (!Array.isArray(segment)) {
      labels.set(segment.name, calcNextTime(currentTime, segment.at, prevTime, labels));
      continue;
    }
    const [subject, keyframes, transition = {}] = segment as [any, any, any];
    if (transition.at !== undefined) currentTime = calcNextTime(currentTime, transition.at, prevTime, labels);
    let maxDuration = 0;
    const resolveValue = (valueKeyframes: any, valueTransition: any, valueSeq: ValueKeyframe[], index = 0, count = 0): void => {
      const list = Array.isArray(valueKeyframes) ? [...valueKeyframes] : [valueKeyframes];
      const { delay = 0, times = defaultOffset(list), type = 'keyframes', repeat, repeatType: _rt, repeatDelay: _rd = 0, ...rest } = valueTransition;
      let { ease = defaultTransition.ease || 'easeOut', duration } = valueTransition;
      const calcDelay = typeof delay === 'function' ? delay(index, count) : delay;
      const generator = isGenerator(type) ? type : type === 'spring' ? spring : undefined;
      if (list.length <= 2 && generator) {
        let delta = 100;
        if (list.length === 2 && list.every((k) => typeof k === 'number')) delta = Math.abs(list[1] - list[0]);
        const springTransition = { ...rest };
        if (duration !== undefined) springTransition.duration = secondsToMilliseconds(duration);
        const e = createGeneratorEasing(springTransition, delta, generator);
        ease = e.ease;
        duration = e.duration;
      }
      duration ??= defaultDuration;
      const startTime = currentTime + calcDelay;
      const t = [...times];
      if (t.length === 1 && t[0] === 0) t[1] = 1;
      const remainder = t.length - list.length;
      if (remainder > 0) fillOffset(t, remainder);
      if (list.length === 1) list.unshift(null);
      if (repeat) {
        if (repeat >= 20) throw new Error('@krate/motion: repeat count too high, must be less than 20');
        duration *= (repeat + 1);
        const origFrames = [...list];
        const origTimes = [...t];
        ease = Array.isArray(ease) ? [...ease] : [ease];
        const origEase = [...ease];
        for (let r = 0; r < repeat; r++) {
          list.push(...origFrames);
          for (let k = 0; k < origFrames.length; k++) {
            t.push(origTimes[k] + (r + 1));
            ease.push(k === 0 ? 'linear' : getEasingForSegment(origEase, k - 1));
          }
        }
        for (let k = 0; k < t.length; k++) t[k] /= repeat + 1;
      }
      const target = startTime + duration;
      addKeyframes(valueSeq, list, ease, t, startTime, target);
      maxDuration = Math.max(calcDelay + duration, maxDuration);
      totalDuration = Math.max(target, totalDuration);
    };
    const subjectSeq = (s: any): Record<string, ValueKeyframe[]> => {
      if (!sequences.has(s)) sequences.set(s, {});
      return sequences.get(s)!;
    };
    const valueSeq = (name: string, seqs: Record<string, ValueKeyframe[]>): ValueKeyframe[] => (seqs[name] ||= []);
    if (isMotionValue(subject)) {
      resolveValue(keyframes, transition, valueSeq('default', subjectSeq(subject)));
    } else {
      const subjects = resolveSubjects(subject, keyframes, scope, cache);
      for (let i = 0; i < subjects.length; i++) {
        const seqs = subjectSeq(subjects[i]);
        for (const key in keyframes) {
          const vt = transition && transition[key] ? { ...transition, ...transition[key] } : { ...transition };
          resolveValue(keyframes[key], vt, valueSeq(key, seqs), i, subjects.length);
        }
      }
    }
    prevTime = currentTime;
    currentTime += maxDuration;
  }
  sequences.forEach((valueSeqs, subject) => {
    for (const key in valueSeqs) {
      const seq = valueSeqs[key].sort(compareByTime);
      const keyframes: any[] = [];
      const offset: number[] = [];
      const easing: any[] = [];
      for (const { at, value, easing: e } of seq) {
        keyframes.push(value);
        offset.push(progress(0, totalDuration, at));
        easing.push(e || 'easeOut');
      }
      if (offset[0] !== 0) {
        offset.unshift(0);
        keyframes.unshift(keyframes[0]);
        easing.unshift('easeInOut');
      }
      if (offset[offset.length - 1] !== 1) {
        offset.push(1);
        keyframes.push(null);
      }
      if (!definitions.has(subject)) definitions.set(subject, { keyframes: {}, transition: {} });
      const def = definitions.get(subject)!;
      def.keyframes[key] = keyframes;
      def.transition[key] = { ...defaultTransition, duration: totalDuration, ease: easing, times: offset, ...sequenceTransition };
    }
  });
  return definitions;
}

function animateSequence(sequence: AnimationSequence, options?: any, scope?: AnimationScope): AnimationPlaybackControls[] {
  const out: AnimationPlaybackControls[] = [];
  createAnimationsFromSequence(sequence, options, scope).forEach(({ keyframes, transition }, subject) => {
    out.push(...animateSubject(subject, isMotionValue(subject) ? keyframes.default : keyframes, isMotionValue(subject) ? transition.default : transition));
  });
  return out;
}

class GroupAnimationWithThen extends GroupAnimation {}

const isSequence = (v: unknown): v is AnimationSequence => Array.isArray(v) && v.some(Array.isArray);

/** animate() options: a transition, per-value transitions, and a stagger() delay for several elements. */
export type DOMAnimationOptions = Omit<Transition, 'delay'> & { delay?: number | ((i: number, total: number) => number); [key: string]: any };

export type AnimateFunction = {
  (sequence: AnimationSequence, options?: any): GroupAnimation;
  (value: MotionValue<any> | number | string, keyframes: any, options?: DOMAnimationOptions): GroupAnimation;
  (subject: ElementOrSelector | object, keyframes: DOMKeyframesDefinition, options?: DOMAnimationOptions): GroupAnimation;
};

/** Creates `animate`, optionally scoped to an element (useAnimate). */
export function createScopedAnimate(scope?: AnimationScope): AnimateFunction {
  return ((subjectOrSequence: any, optionsOrKeyframes?: any, options?: any) => {
    let animations: AnimationPlaybackControls[];
    let onComplete: (() => void) | undefined;
    if (isSequence(subjectOrSequence)) {
      animations = animateSequence(subjectOrSequence, optionsOrKeyframes, scope);
    } else {
      const { onComplete: done, ...rest } = options || {};
      if (typeof done === 'function') onComplete = done;
      animations = animateSubject(subjectOrSequence, optionsOrKeyframes, rest, scope);
    }
    const animation = new GroupAnimationWithThen(animations);
    if (onComplete) void animation.finished.then(onComplete);
    if (scope) {
      scope.animations.push(animation);
      void animation.finished.then(() => removeItem(scope.animations, animation));
    }
    return animation;
  }) as AnimateFunction;
}

/** Animates motion values, plain values, elements, selectors, objects and timelines. */
export const animate: AnimateFunction = /*@__PURE__*/ createScopedAnimate();

export type StaggerOrigin = 'first' | 'last' | 'center' | number;

/** Delays for `delay` in animate() or `delayChildren`: `stagger(0.1, { from: "center" })`. */
export function stagger(duration = 0.1, { startDelay = 0, from = 0, ease }: { startDelay?: number; from?: StaggerOrigin; ease?: any } = {}): (i: number, total: number) => number {
  return (i, total) => {
    const fromIndex = typeof from === 'number' ? from : from === 'first' ? 0 : from === 'last' ? total - 1 : (total - 1) / 2;
    let delay = duration * Math.abs(fromIndex - i);
    if (ease) {
      const max = total * duration;
      delay = easingDefinitionToFunction(ease)(delay / max) * max;
    }
    return startDelay + delay;
  };
}

export interface LegacyAnimationControls extends AnimationControlsLike {
  set(definition: any): void;
  stop(): void;
  mount(): () => void;
}

function setVariants(node: MotionNode, labels: string[]): void {
  for (const key of [...labels].reverse()) {
    const variant = node.getVariant(key);
    if (variant) setTarget(node, variant);
    node.variantChildren?.forEach((child) => setVariants(child, labels));
  }
}

/** Controls passed to the `animate` prop of one or more elements (useAnimation). */
export function animationControls(): LegacyAnimationControls {
  let hasMounted = false;
  const subscribers = new Set<MotionNode>();
  const controls: LegacyAnimationControls = {
    subscribe(node) {
      subscribers.add(node);
      return () => void subscribers.delete(node);
    },
    start(definition, transitionOverride) {
      if (!hasMounted) throw new Error('@krate/motion: controls.start() should only be called after a component has mounted (in an effect or onMount).');
      const out: Array<Promise<any>> = [];
      subscribers.forEach((node) => out.push(animateVisualElement(node, definition, { transitionOverride })));
      return Promise.all(out);
    },
    set(definition) {
      if (!hasMounted) throw new Error('@krate/motion: controls.set() should only be called after a component has mounted.');
      subscribers.forEach((node) => {
        if (Array.isArray(definition)) setVariants(node, definition);
        else if (typeof definition === 'string') setVariants(node, [definition]);
        else setTarget(node, definition);
      });
    },
    stop() {
      subscribers.forEach((node) => node.values.forEach((v) => v.stop()));
    },
    mount() {
      hasMounted = true;
      return () => {
        hasMounted = false;
        controls.stop();
      };
    },
  };
  return controls;
}

export { rootValueTransition as getValueTransition };
