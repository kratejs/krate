// MotionNode: the engine side of one motion element. It owns the element's
// motion values, resolves variants, runs the animation state machine
// (animate / while* gestures / exit, in priority order) and writes styles on
// the frame loop. Hosts (compiled Krate elements, Preact islands) only pass it
// props, a parent and a presence/config scope. Ported from framer-motion
// (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

import { animateMotionValue, getValueTransition, type Transition } from './animation.js';
import { cancelFrame, frame, microtask, time } from './frameloop.js';
import { extractEventInfo, hover, observeIntersection, press, addDomEvent } from './gestures.js';
import { isMotionValue, motionValue, type AnimationPlaybackControls, type MotionValue } from './motion-value.js';
import {
  buildHTMLStyles,
  buildSVGAttrs,
  createRenderState,
  isSVGComponent,
  positionalKeys,
  readDOMValue,
  renderHTML,
  renderSVG,
  transformProps,
  type RenderState,
} from './render.js';
import { complex, findValueType, getAnimatableNone } from './values.js';
import { isNumericalString, isZeroValueString, SubscriptionManager, warnOnce } from './utils.js';

export type VariantLabels = string | string[];
export type TargetAndTransition = Record<string, any> & { transition?: Transition; transitionEnd?: Record<string, any> };
export type Variant = TargetAndTransition | ((custom: any, current: Record<string, any>, velocity: Record<string, any>) => TargetAndTransition | string);
export type Variants = Record<string, Variant>;

export interface AnimationControlsLike {
  start(definition: any, transitionOverride?: Transition): Promise<any>;
  subscribe(node: MotionNode): () => void;
}

export type AnimationType = 'animate' | 'whileInView' | 'whileFocus' | 'whileHover' | 'whileTap' | 'whileDrag' | 'exit';

export const variantPriorityOrder: AnimationType[] = ['animate', 'whileInView', 'whileFocus', 'whileHover', 'whileTap', 'whileDrag', 'exit'];
export const variantProps = ['initial', ...variantPriorityOrder];

export const isVariantLabel = (v: unknown): v is VariantLabels => typeof v === 'string' || Array.isArray(v);
export const isAnimationControls = (v: unknown): v is AnimationControlsLike =>
  v !== null && typeof v === 'object' && typeof (v as AnimationControlsLike).start === 'function';
export const isKeyframesTarget = (v: unknown): v is any[] => Array.isArray(v);

export function isControllingVariants(props: Record<string, any>): boolean {
  return isAnimationControls(props.animate) || variantProps.some((name) => isVariantLabel(props[name]));
}

export function isVariantNode(props: Record<string, any>): boolean {
  return Boolean(isControllingVariants(props) || props.variants);
}

function shallowCompare(next: any[], prev: unknown): boolean {
  if (!Array.isArray(prev) || prev.length !== next.length) return false;
  for (let i = 0; i < prev.length; i++) if (prev[i] !== next[i]) return false;
  return true;
}

/** Presence of a node: whether it is leaving, and the AnimatePresence custom value. */
export interface PresenceContext {
  isPresent: boolean;
  initial?: false | VariantLabels;
  custom?: any;
}

/** MotionConfig values a node reads. */
export interface ConfigContext {
  transition?: Transition;
  reducedMotion?: 'user' | 'always' | 'never';
  transformPagePoint?: (p: { x: number; y: number }) => { x: number; y: number };
  isStatic?: boolean;
  nonce?: string;
}

// Reduced motion

export const prefersReducedMotion: { current: boolean | null } = { current: null };
export const hasReducedMotionListener = { current: false };
const reducedMotionSubscribers = new SubscriptionManager<(v: boolean) => void>();

export function initPrefersReducedMotion(): void {
  hasReducedMotionListener.current = true;
  if (typeof window === 'undefined') return;
  if (window.matchMedia) {
    const mq = window.matchMedia('(prefers-reduced-motion)');
    const set = (): void => {
      prefersReducedMotion.current = mq.matches;
      reducedMotionSubscribers.notify(mq.matches);
    };
    if (mq.addEventListener) mq.addEventListener('change', set);
    set();
  } else {
    prefersReducedMotion.current = false;
  }
}

/** Subscribes to changes of the device's reduced-motion setting. */
export function onReducedMotionChange(cb: (v: boolean) => void): () => void {
  if (!hasReducedMotionListener.current) initPrefersReducedMotion();
  return reducedMotionSubscribers.add(cb);
}

// Variants

function getValueState(node?: MotionNode): [Record<string, any>, Record<string, any>] {
  const state: [Record<string, any>, Record<string, any>] = [{}, {}];
  node?.values.forEach((value, key) => {
    state[0][key] = value.get();
    state[1][key] = value.getVelocity();
  });
  return state;
}

export function resolveVariantFromProps(props: Record<string, any>, definition: any, custom?: any, node?: MotionNode): TargetAndTransition | undefined {
  if (typeof definition === 'function') {
    const [current, velocity] = getValueState(node);
    definition = definition(custom !== undefined ? custom : props.custom, current, velocity);
  }
  if (typeof definition === 'string') definition = props.variants && props.variants[definition];
  if (typeof definition === 'function') {
    const [current, velocity] = getValueState(node);
    definition = definition(custom !== undefined ? custom : props.custom, current, velocity);
  }
  return definition;
}

export function resolveVariant(node: MotionNode, definition: any, custom?: any): TargetAndTransition | undefined {
  const props = node.getProps();
  return resolveVariantFromProps(props, definition, custom !== undefined ? custom : props.custom, node);
}

/**
 * The values an element starts with, from `initial` (or `animate` when the
 * initial animation is blocked by `initial={false}` here or on its
 * AnimatePresence), its inherited variant labels and motion values in style.
 * This is also what the server renders.
 */
export function makeLatestValues(props: Record<string, any>, context: { initial?: any; animate?: any } | undefined, presence: PresenceContext | null | undefined, motionValues: Record<string, any>): Record<string, any> {
  const values: Record<string, any> = {};
  for (const key in motionValues) {
    const v = motionValues[key];
    values[key] = isMotionValue(v) ? v.get() : v;
  }
  let { initial, animate } = props;
  if (context && isVariantNode(props) && !isControllingVariants(props) && props.inherit !== false) {
    if (initial === undefined) initial = context.initial;
    if (animate === undefined) animate = context.animate;
  }
  const blocked = (presence ? presence.initial === false : false) || initial === false;
  const toSet = blocked ? animate : initial;
  if (toSet && typeof toSet !== 'boolean' && !isAnimationControls(toSet)) {
    for (const def of Array.isArray(toSet) ? toSet : [toSet]) {
      const resolved = resolveVariantFromProps(props, def);
      if (!resolved) continue;
      const { transitionEnd, transition: _t, ...target } = resolved;
      for (const key in target) {
        let v = target[key];
        if (Array.isArray(v)) v = v[blocked ? v.length - 1 : 0];
        if (v !== null) values[key] = v;
      }
      for (const key in transitionEnd) values[key] = transitionEnd[key];
    }
  }
  return values;
}

/** The variant labels a node passes down to its children. */
export function getVariantContext(node?: MotionNode | null): Record<string, any> | undefined {
  if (!node) return undefined;
  if (!node.isControllingVariants) {
    const ctx = node.parent ? getVariantContext(node.parent) || {} : {};
    if (node.props.initial !== undefined) ctx.initial = node.props.initial;
    return ctx;
  }
  const ctx: Record<string, any> = {};
  for (const name of variantProps) {
    const p = node.props[name];
    if (isVariantLabel(p) || p === false) ctx[name] = p;
  }
  return ctx;
}

/** Context a child created under `parent` inherits (initial/animate labels). */
export function childVariantContext(parent: MotionNode | null): { initial?: any; animate?: any } | undefined {
  if (!parent) return undefined;
  return getVariantContext(parent);
}

function setMotionValue(node: MotionNode, key: string, value: any): void {
  if (node.hasValue(key)) node.getValue(key)!.set(value);
  else node.addValue(key, motionValue(value));
}

/** Jumps a node to a target without animating (transitionEnd, controls.set). */
export function setTarget(node: MotionNode, definition: any): void {
  const resolved = resolveVariant(node, definition);
  const { transitionEnd = {}, transition: _t = {}, ...rest } = resolved || ({} as TargetAndTransition);
  const target: Record<string, any> = { ...rest, ...transitionEnd };
  for (const key in target) {
    const v = target[key];
    setMotionValue(node, key, isKeyframesTarget(v) ? v[v.length - 1] || 0 : v);
  }
}

export function calcChildStagger(children: Set<MotionNode>, child: MotionNode, delayChildren: any, staggerChildren = 0, staggerDirection = 1): number {
  const index = Array.from(children)
    .sort((a, b) => a.sortNodePosition(b))
    .indexOf(child);
  const n = children.size;
  if (typeof delayChildren === 'function') return delayChildren(index, n);
  return staggerDirection === 1 ? index * staggerChildren : (n - 1) * staggerChildren - index * staggerChildren;
}

interface AnimateOptions {
  delay?: number;
  transitionOverride?: Transition;
  custom?: any;
  type?: AnimationType;
}

function shouldBlockAnimation({ protectedKeys, needsAnimating }: TypeState, key: string): boolean {
  const block = Object.prototype.hasOwnProperty.call(protectedKeys, key) && needsAnimating[key] !== true;
  needsAnimating[key] = false;
  return block;
}

export function animateTarget(node: MotionNode, targetAndTransition: TargetAndTransition, { delay = 0, transitionOverride, type }: AnimateOptions = {}): AnimationPlaybackControls[] {
  let { transition = node.getDefaultTransition(), transitionEnd, ...target } = targetAndTransition;
  if (transitionOverride) transition = transitionOverride;
  const animations: AnimationPlaybackControls[] = [];
  const typeState = type && node.animationState && node.animationState.getState()[type];
  for (const key in target) {
    const value = node.getValue(key, node.latestValues[key] ?? null)!;
    const valueTarget = target[key];
    if (valueTarget === undefined || (typeState && shouldBlockAnimation(typeState, key))) continue;
    const valueTransition: Transition = { delay, ...getValueTransition(transition || {}, key) };
    const current = value.get();
    if (current !== undefined && !value.isAnimating() && !Array.isArray(valueTarget) && valueTarget === current && !valueTransition.velocity) continue;
    const reduce = node.shouldReduceMotion && positionalKeys.has(key);
    void value.start(animateMotionValue(key, value, valueTarget, reduce ? { type: false } : valueTransition, node));
    if (value.animation) animations.push(value.animation);
  }
  if (transitionEnd) {
    void Promise.all(animations).then(() => {
      frame.update(() => {
        if (transitionEnd) setTarget(node, transitionEnd);
      });
    });
  }
  return animations;
}

export function animateVariant(node: MotionNode, variant: string, options: AnimateOptions = {}): Promise<any> {
  const resolved = resolveVariant(node, variant, options.type === 'exit' ? node.presence?.custom : undefined);
  let { transition = node.getDefaultTransition() || {} } = resolved || {};
  if (options.transitionOverride) transition = options.transitionOverride;
  const getAnimation = resolved ? () => Promise.all(animateTarget(node, resolved, options)) : () => Promise.resolve();
  const getChildren =
    node.variantChildren && node.variantChildren.size
      ? (forwardDelay = 0) => {
          const { delayChildren = 0, staggerChildren, staggerDirection } = transition as Transition;
          return animateChildren(node, variant, forwardDelay, delayChildren, staggerChildren, staggerDirection, options);
        }
      : () => Promise.resolve();
  const { when } = transition as Transition;
  if (when) {
    const [first, last] = when === 'beforeChildren' ? [getAnimation, getChildren] : [getChildren, getAnimation];
    return first().then(() => last());
  }
  return Promise.all([getAnimation(), getChildren(options.delay)]);
}

function animateChildren(node: MotionNode, variant: string, delay = 0, delayChildren: any = 0, staggerChildren = 0, staggerDirection = 1, options: AnimateOptions): Promise<any> {
  const animations: Array<Promise<any>> = [];
  for (const child of node.variantChildren!) {
    child.notify('AnimationStart', variant);
    animations.push(
      animateVariant(child, variant, {
        ...options,
        delay: delay + (typeof delayChildren === 'function' ? 0 : delayChildren) + calcChildStagger(node.variantChildren!, child, delayChildren, staggerChildren, staggerDirection),
      }).then(() => child.notify('AnimationComplete', variant)),
    );
  }
  return Promise.all(animations);
}

/** Animates a node to a variant label, labels, a target or a function. */
export function animateVisualElement(node: MotionNode, definition: any, options: AnimateOptions = {}): Promise<void> {
  node.notify('AnimationStart', definition);
  let animation: Promise<any>;
  if (Array.isArray(definition)) {
    animation = Promise.all(definition.map((v) => animateVariant(node, v, options)));
  } else if (typeof definition === 'string') {
    animation = animateVariant(node, definition, options);
  } else {
    const resolved = typeof definition === 'function' ? resolveVariant(node, definition, options.custom) : definition;
    animation = Promise.all(animateTarget(node, resolved, options));
  }
  return animation.then(() => {
    node.notify('AnimationComplete', definition);
  });
}

// Animation state

interface TypeState {
  isActive: boolean;
  protectedKeys: Record<string, true>;
  needsAnimating: Record<string, boolean>;
  prevResolvedValues: Record<string, any>;
  prevProp?: any;
}

const createTypeState = (isActive = false): TypeState => ({ isActive, protectedKeys: {}, needsAnimating: {}, prevResolvedValues: {} });
const createState = (): Record<AnimationType, TypeState> => ({
  animate: createTypeState(true),
  whileInView: createTypeState(),
  whileHover: createTypeState(),
  whileTap: createTypeState(),
  whileDrag: createTypeState(),
  whileFocus: createTypeState(),
  exit: createTypeState(),
});

function checkVariantsDidChange(prev: any, next: any): boolean {
  if (typeof next === 'string') return next !== prev;
  if (Array.isArray(next)) return !shallowCompare(next, prev);
  return false;
}

export interface AnimationState {
  animateChanges(changedActiveType?: AnimationType): Promise<any>;
  setActive(type: AnimationType, isActive: boolean): Promise<any>;
  setAnimateFunction(make: (node: MotionNode) => (animations: Array<{ animation: any; options?: AnimateOptions }>) => Promise<any>): void;
  getState(): Record<AnimationType, TypeState>;
  reset(): void;
}

const reversePriorityOrder = [...variantPriorityOrder].reverse();

export function createAnimationState(node: MotionNode): AnimationState {
  let animate = (list: Array<{ animation: any; options?: AnimateOptions }>) => Promise.all(list.map(({ animation, options }) => animateVisualElement(node, animation, options)));
  let state = createState();
  let isInitialRender = true;

  const buildResolved = (type: AnimationType) => (acc: Record<string, any>, def: any) => {
    const resolved = resolveVariant(node, def, type === 'exit' ? node.presence?.custom : undefined);
    if (resolved) {
      const { transition: _t, transitionEnd, ...target } = resolved;
      acc = { ...acc, ...target, ...transitionEnd };
    }
    return acc;
  };

  function animateChanges(changedActiveType?: AnimationType): Promise<any> {
    const { props } = node;
    const context = getVariantContext(node.parent) || {};
    const animations: Array<{ animation: any; options?: AnimateOptions }> = [];
    const removedKeys = new Set<string>();
    let encountered: Record<string, any> = {};
    let removedVariantIndex = Infinity;
    for (let i = 0; i < reversePriorityOrder.length; i++) {
      const type = reversePriorityOrder[i];
      const typeState = state[type];
      const prop = props[type] !== undefined ? props[type] : context[type];
      const propIsVariant = isVariantLabel(prop);
      const activeDelta = type === changedActiveType ? typeState.isActive : null;
      if (activeDelta === false) removedVariantIndex = i;
      let isInherited = prop === context[type] && prop !== props[type] && propIsVariant;
      if (isInherited && isInitialRender && node.manuallyAnimateOnMount) isInherited = false;
      typeState.protectedKeys = { ...encountered };
      if ((!typeState.isActive && activeDelta === null) || (!prop && !typeState.prevProp) || isAnimationControls(prop) || typeof prop === 'boolean') continue;
      const variantDidChange = checkVariantsDidChange(typeState.prevProp, prop);
      let shouldAnimateType = variantDidChange || (type === changedActiveType && typeState.isActive && !isInherited && propIsVariant) || (i > removedVariantIndex && propIsVariant);
      let handledRemoved = false;
      const list = Array.isArray(prop) ? prop : [prop];
      let resolvedValues = list.reduce(buildResolved(type), {});
      if (activeDelta === false) resolvedValues = {};
      const { prevResolvedValues = {} } = typeState;
      const allKeys = { ...prevResolvedValues, ...resolvedValues };
      const markToAnimate = (key: string): void => {
        shouldAnimateType = true;
        if (removedKeys.has(key)) {
          handledRemoved = true;
          removedKeys.delete(key);
        }
        typeState.needsAnimating[key] = true;
        const mv = node.getValue(key) as (MotionValue & { liveStyle?: boolean }) | undefined;
        if (mv) mv.liveStyle = false;
      };
      for (const key in allKeys) {
        const next = resolvedValues[key];
        const prev = prevResolvedValues[key];
        if (Object.prototype.hasOwnProperty.call(encountered, key)) continue;
        const changed = isKeyframesTarget(next) && isKeyframesTarget(prev) ? !shallowCompare(next, prev) : next !== prev;
        if (changed) {
          if (next !== undefined && next !== null) markToAnimate(key);
          else removedKeys.add(key);
        } else if (next !== undefined && removedKeys.has(key)) {
          markToAnimate(key);
        } else {
          typeState.protectedKeys[key] = true;
        }
      }
      typeState.prevProp = prop;
      typeState.prevResolvedValues = resolvedValues;
      if (typeState.isActive) encountered = { ...encountered, ...resolvedValues };
      if (isInitialRender && node.blockInitialAnimation) shouldAnimateType = false;
      const willAnimateViaParent = isInherited && variantDidChange;
      const needsAnimating = !willAnimateViaParent || handledRemoved;
      if (shouldAnimateType && needsAnimating) {
        for (const animation of list) {
          const options: AnimateOptions = { type };
          if (typeof animation === 'string' && isInitialRender && !willAnimateViaParent && node.manuallyAnimateOnMount && node.parent) {
            const { parent } = node;
            const parentVariant = resolveVariant(parent, animation);
            if (parent.enteringChildren && parentVariant) {
              const { delayChildren } = parentVariant.transition || {};
              options.delay = calcChildStagger(parent.enteringChildren, node, delayChildren);
            }
          }
          animations.push({ animation, options });
        }
      }
    }
    if (removedKeys.size) {
      const fallback: Record<string, any> = {};
      if (typeof props.initial !== 'boolean') {
        const initialTransition = resolveVariant(node, Array.isArray(props.initial) ? props.initial[0] : props.initial);
        if (initialTransition && initialTransition.transition) fallback.transition = initialTransition.transition;
      }
      removedKeys.forEach((key) => {
        const target = node.getBaseTarget(key);
        const mv = node.getValue(key) as (MotionValue & { liveStyle?: boolean }) | undefined;
        if (mv) mv.liveStyle = true;
        fallback[key] = target ?? null;
      });
      animations.push({ animation: fallback });
    }
    let shouldAnimate = Boolean(animations.length);
    if (isInitialRender && (props.initial === false || props.initial === props.animate) && !node.manuallyAnimateOnMount) shouldAnimate = false;
    isInitialRender = false;
    return shouldAnimate ? animate(animations) : Promise.resolve();
  }

  function setActive(type: AnimationType, isActive: boolean): Promise<any> {
    if (state[type].isActive === isActive) return Promise.resolve();
    node.variantChildren?.forEach((child) => child.animationState?.setActive(type, isActive));
    state[type].isActive = isActive;
    const result = animateChanges(type);
    for (const key in state) state[key as AnimationType].protectedKeys = {};
    return result;
  }

  return {
    animateChanges,
    setActive,
    setAnimateFunction(make) {
      animate = make(node);
    },
    getState: () => state,
    reset() {
      state = createState();
    },
  };
}

// Features

/** A piece of behaviour (a gesture, drag, layout) attached to a node while its props enable it. */
export abstract class Feature {
  isMounted = false;
  constructor(public node: MotionNode) {}
  abstract mount(): void;
  update(): void {}
  unmount(): void {}
}

export interface FeatureDefinition {
  isEnabled: (props: Record<string, any>) => boolean;
  Feature: new (node: MotionNode) => Feature;
}

function handleHover(node: MotionNode, event: PointerEvent, lifecycle: 'Start' | 'End'): void {
  const { props } = node;
  if (node.animationState && props.whileHover) void node.animationState.setActive('whileHover', lifecycle === 'Start');
  const cb = props['onHover' + lifecycle];
  if (cb) frame.postRender(() => cb(event, extractEventInfo(event)));
}

class HoverGesture extends Feature {
  private cancel?: () => void;
  mount(): void {
    const el = this.node.current;
    if (!el) return;
    this.cancel = hover(el, (_el, start) => {
      handleHover(this.node, start, 'Start');
      return (end) => handleHover(this.node, end, 'End');
    });
  }
  unmount(): void {
    this.cancel?.();
  }
}

function handlePress(node: MotionNode, event: PointerEvent, lifecycle: 'Start' | 'End' | 'Cancel'): void {
  const { props } = node;
  if (typeof HTMLButtonElement !== 'undefined' && node.current instanceof HTMLButtonElement && node.current.disabled) return;
  if (node.animationState && props.whileTap) void node.animationState.setActive('whileTap', lifecycle === 'Start');
  const cb = props['onTap' + (lifecycle === 'End' ? '' : lifecycle)];
  if (cb) frame.postRender(() => cb(event, extractEventInfo(event)));
}

class PressGesture extends Feature {
  private cancel?: () => void;
  mount(): void {
    const el = this.node.current;
    if (!el) return;
    this.cancel = press(
      el,
      (_el, start) => {
        handlePress(this.node, start, 'Start');
        return (end, { success }) => handlePress(this.node, end, success ? 'End' : 'Cancel');
      },
      { useGlobalTarget: this.node.props.globalTapTarget },
    );
  }
  unmount(): void {
    this.cancel?.();
  }
}

class FocusGesture extends Feature {
  private isActive = false;
  private cancel?: () => void;
  mount(): void {
    const el = this.node.current;
    if (!el) return;
    const offFocus = addDomEvent(el, 'focus', () => {
      let visible = false;
      try {
        visible = el.matches(':focus-visible');
      } catch {
        visible = true;
      }
      if (!visible || !this.node.animationState) return;
      void this.node.animationState.setActive('whileFocus', true);
      this.isActive = true;
    });
    const offBlur = addDomEvent(el, 'blur', () => {
      if (!this.isActive || !this.node.animationState) return;
      void this.node.animationState.setActive('whileFocus', false);
      this.isActive = false;
    });
    this.cancel = () => {
      offFocus();
      offBlur();
    };
  }
  unmount(): void {
    this.cancel?.();
  }
}

class InViewFeature extends Feature {
  private hasEnteredView = false;
  private isInView = false;
  private stop?: () => void;
  private start(): void {
    this.stop?.();
    const { viewport = {} } = this.node.getProps();
    const { root, margin: rootMargin, amount = 'some', once } = viewport;
    if (typeof IntersectionObserver === 'undefined' || !this.node.current) return;
    this.stop = observeIntersection(
      this.node.current,
      { root: root ? root.current ?? root : undefined, rootMargin, threshold: typeof amount === 'number' ? amount : amount === 'all' ? 1 : 0 },
      (entry) => {
        const { isIntersecting } = entry;
        if (this.isInView === isIntersecting) return;
        this.isInView = isIntersecting;
        if (once && !isIntersecting && this.hasEnteredView) return;
        if (isIntersecting) this.hasEnteredView = true;
        if (this.node.animationState) void this.node.animationState.setActive('whileInView', isIntersecting);
        const { onViewportEnter, onViewportLeave } = this.node.getProps();
        const cb = isIntersecting ? onViewportEnter : onViewportLeave;
        if (cb) cb(entry);
      },
    );
  }
  mount(): void {
    this.start();
  }
  update(): void {
    const { props, prevProps } = this.node;
    const v = props.viewport || {};
    const p = (prevProps && prevProps.viewport) || {};
    if (['amount', 'margin', 'root'].some((k) => v[k] !== p[k])) this.start();
  }
  unmount(): void {
    this.stop?.();
  }
}

class AnimationFeature extends Feature {
  private unmountControls?: () => void;
  private subscribe(): void {
    this.unmountControls?.();
    this.unmountControls = undefined;
    const { animate } = this.node.getProps();
    if (isAnimationControls(animate)) this.unmountControls = animate.subscribe(this.node);
  }
  mount(): void {
    this.subscribe();
  }
  update(): void {
    if (this.node.getProps().animate !== this.node.prevProps?.animate) this.subscribe();
  }
  unmount(): void {
    this.node.animationState.reset();
    this.unmountControls?.();
  }
}

/** Feature definitions; drag, pan and layout register themselves from their own modules. */
export const featureDefinitions: Record<string, FeatureDefinition | undefined> = {
  animation: { isEnabled: () => true, Feature: AnimationFeature },
  hover: { isEnabled: (p) => !!(p.whileHover || p.onHoverStart || p.onHoverEnd), Feature: HoverGesture },
  tap: { isEnabled: (p) => !!(p.whileTap || p.onTap || p.onTapStart || p.onTapCancel), Feature: PressGesture },
  focus: { isEnabled: (p) => !!p.whileFocus, Feature: FocusGesture },
  inView: { isEnabled: (p) => !!(p.whileInView || p.onViewportEnter || p.onViewportLeave), Feature: InViewFeature },
};

/** Adds feature definitions (drag, pan, layout) to every node. */
export function loadFeatures(defs: Record<string, FeatureDefinition>): void {
  for (const key in defs) featureDefinitions[key] = defs[key];
}

// The node

const propEventHandlers = ['AnimationStart', 'AnimationComplete', 'Update', 'BeforeLayoutMeasure', 'LayoutMeasure', 'LayoutAnimationStart', 'LayoutAnimationComplete'];

/** Element to node, for parent lookups through the DOM and animate() on elements. */
export const nodeStore: WeakMap<object, MotionNode> = new WeakMap();

export interface MotionNodeOptions {
  parent?: MotionNode | null;
  props: Record<string, any>;
  presence?: PresenceContext | null;
  config?: ConfigContext | null;
  blockInitialAnimation?: boolean;
  svg?: boolean;
  tag?: string;
  /** Values the element was rendered with (the server style), when known. */
  latestValues?: Record<string, any>;
  /** Extra features for this node (drag, layout) on top of the shared ones. */
  features?: Record<string, FeatureDefinition | undefined>;
}

export class MotionNode {
  current: (HTMLElement | SVGElement) | null = null;
  type: 'html' | 'svg';
  isSVGTag = false;
  parent: MotionNode | null;
  props: Record<string, any>;
  prevProps?: Record<string, any>;
  presence: PresenceContext | null;
  prevPresence: PresenceContext | null = null;
  config: ConfigContext;
  depth: number;
  children = new Set<MotionNode>();
  enteringChildren?: Set<MotionNode>;
  variantChildren?: Set<MotionNode>;
  isVariantNode = false;
  isControllingVariants = false;
  shouldReduceMotion: boolean | null = null;
  blockInitialAnimation: boolean;
  manuallyAnimateOnMount: boolean;
  values = new Map<string, MotionValue>();
  latestValues: Record<string, any>;
  baseTarget: Record<string, any>;
  initialValues: Record<string, any>;
  renderState: RenderState = createRenderState();
  animationState!: AnimationState;
  features: Record<string, Feature | undefined> = {};
  projection?: any;
  /** The LayoutGroup scope layoutId is namespaced by. */
  layoutScope: any = null;
  removeFromVariantTree?: () => void;
  private valueSubscriptions = new Map<string, () => void>();
  private prevMotionValues: Record<string, any> = {};
  private events: Record<string, SubscriptionManager> = {};
  private propEventSubscriptions: Record<string, () => void> = {};
  private renderScheduledAt = 0;
  private childSubscription?: () => void;
  private reducedMotionOff?: () => void;
  private extraFeatures?: Record<string, FeatureDefinition | undefined>;

  constructor({ parent = null, props, presence = null, config = null, blockInitialAnimation, svg, tag, latestValues, features }: MotionNodeOptions) {
    this.extraFeatures = features;
    this.type = (svg ?? isSVGComponent(tag)) ? 'svg' : 'html';
    this.parent = parent;
    this.props = props;
    this.presence = presence;
    this.config = config || {};
    this.depth = parent ? parent.depth + 1 : 0;
    this.blockInitialAnimation = Boolean(blockInitialAnimation);
    this.isControllingVariants = isControllingVariants(props);
    this.isVariantNode = isVariantNode(props);
    if (this.isVariantNode) this.variantChildren = new Set();
    this.manuallyAnimateOnMount = Boolean(parent && parent.current);
    const scraped = this.scrapeMotionValues(props, {});
    this.latestValues = latestValues || makeLatestValues(props, childVariantContext(parent), presence, scraped);
    this.baseTarget = { ...this.latestValues };
    this.initialValues = props.initial ? { ...this.latestValues } : {};
    for (const key in scraped) {
      const v = scraped[key];
      if (this.latestValues[key] !== undefined && isMotionValue(v)) v.set(this.latestValues[key]);
    }
    this.animationState = createAnimationState(this);
  }

  notifyUpdate = (): void => this.notify('Update', this.latestValues);

  render = (): void => {
    if (!this.current) return;
    this.build();
    if (this.type === 'svg') renderSVG(this.current as SVGElement, this.renderState);
    else renderHTML(this.current, this.renderState);
    this.projection?.applyProjectionStyles?.(this.current.style, this.props.style);
  };

  scheduleRender = (): void => {
    const now = time.now();
    if (this.renderScheduledAt < now) {
      this.renderScheduledAt = now;
      frame.render(this.render, false, true);
    }
  };

  scheduleRenderMicrotask(): void {
    microtask.render(this.render);
  }

  build(): void {
    this.renderState = createRenderState();
    if (this.type === 'svg') buildSVGAttrs(this.renderState, this.latestValues, this.isSVGTag, this.props.transformTemplate, this.props.style);
    else buildHTMLStyles(this.renderState, this.latestValues, this.props.transformTemplate);
  }

  /** Motion values (and forced transform values) found in style and, for SVG, in props. */
  scrapeMotionValues(props: Record<string, any>, prevProps: Record<string, any>): Record<string, any> {
    const style = styleObject(props.style);
    const prevStyle = styleObject(prevProps.style);
    const out: Record<string, any> = {};
    for (const key in style) {
      if (isMotionValue(style[key]) || (prevStyle && isMotionValue(prevStyle[key])) || isForcedMotionValue(key, props) || (this.getValue(key) as any)?.liveStyle !== undefined) out[key] = style[key];
    }
    if (this.type === 'svg') {
      for (const key in props) {
        if (isMotionValue(props[key]) || isMotionValue(prevProps[key])) {
          out[transformProps.has(key) ? 'attr' + key.charAt(0).toUpperCase() + key.substring(1) : key] = props[key];
        }
      }
    }
    return out;
  }

  mount(instance: HTMLElement | SVGElement): void {
    this.current = instance;
    this.isSVGTag = this.type === 'svg' && instance.tagName.toLowerCase() === 'svg';
    nodeStore.set(instance, this);
    if (this.projection && !this.projection.instance) this.projection.mount(instance);
    if (this.parent && this.isVariantNode && !this.isControllingVariants) this.removeFromVariantTree = this.parent.addVariantChild(this);
    this.values.forEach((value, key) => this.bindToMotionValue(key, value));
    this.updateReducedMotion();
    if (this.config.reducedMotion === 'user' || this.config.reducedMotion === undefined) {
      this.reducedMotionOff = onReducedMotionChange(() => this.updateReducedMotion());
    }
    this.parent?.addChild(this);
    this.update(this.props, this.presence);
  }

  private updateReducedMotion(): void {
    if (!hasReducedMotionListener.current) initPrefersReducedMotion();
    const cfg = this.config.reducedMotion;
    this.shouldReduceMotion = cfg === 'never' ? false : cfg === 'always' ? true : prefersReducedMotion.current;
  }

  unmount(): void {
    this.projection?.unmount();
    cancelFrame(this.notifyUpdate);
    cancelFrame(this.render);
    this.valueSubscriptions.forEach((remove) => remove());
    this.valueSubscriptions.clear();
    this.removeFromVariantTree?.();
    this.parent?.removeChild(this);
    this.reducedMotionOff?.();
    for (const key in this.events) this.events[key].clear();
    for (const key in this.features) {
      const f = this.features[key];
      if (f) {
        f.unmount();
        f.isMounted = false;
      }
    }
    this.features = {};
    this.childSubscription?.();
    if (this.current && nodeStore.get(this.current) === this) nodeStore.delete(this.current);
    this.current = null;
  }

  addChild(child: MotionNode): void {
    this.children.add(child);
    (this.enteringChildren ??= new Set()).add(child);
  }

  removeChild(child: MotionNode): void {
    this.children.delete(child);
    this.enteringChildren?.delete(child);
  }

  bindToMotionValue(key: string, value: MotionValue): void {
    this.valueSubscriptions.get(key)?.();
    const isTransform = transformProps.has(key);
    const off = value.on('change', (latest) => {
      this.latestValues[key] = latest;
      if (this.props.onUpdate) frame.preRender(this.notifyUpdate);
      if (isTransform && this.projection) this.projection.isTransformDirty = true;
      this.scheduleRender();
    });
    this.valueSubscriptions.set(key, () => {
      off();
      if (value.owner) value.stop();
    });
  }

  sortNodePosition(other: MotionNode): number {
    if (!this.current || !other.current || this.type !== other.type) return 0;
    return this.current.compareDocumentPosition(other.current) & 2 ? 1 : -1;
  }

  /** Mounts, updates and unmounts features after props changed. */
  updateFeatures(): void {
    const defs = this.extraFeatures ? { ...featureDefinitions, ...this.extraFeatures } : featureDefinitions;
    for (const key in defs) {
      const def = defs[key];
      if (!def) continue;
      const enabled = def.isEnabled(this.props);
      if (!this.features[key] && enabled) this.features[key] = new def.Feature(this);
      const f = this.features[key];
      if (!f) continue;
      if (f.isMounted) f.update();
      else if (this.current) {
        f.mount();
        f.isMounted = true;
      }
    }
  }

  measureViewportBox(): { x: { min: number; max: number }; y: { min: number; max: number } } {
    if (!this.current) return { x: { min: 0, max: 0 }, y: { min: 0, max: 0 } };
    const r = this.current.getBoundingClientRect();
    return { x: { min: r.left, max: r.right }, y: { min: r.top, max: r.bottom } };
  }

  getStaticValue(key: string): any {
    return this.latestValues[key];
  }

  setStaticValue(key: string, value: any): void {
    this.latestValues[key] = value;
  }

  /** Applies new props: event handler props, motion values in style, text children motion values. */
  update(props: Record<string, any>, presence: PresenceContext | null): void {
    if (props.transformTemplate || this.props.transformTemplate) this.scheduleRender();
    this.prevProps = this.props;
    this.props = props;
    this.prevPresence = this.presence;
    this.presence = presence;
    this.isControllingVariants = isControllingVariants(props);
    for (const key of propEventHandlers) {
      if (this.propEventSubscriptions[key]) {
        this.propEventSubscriptions[key]();
        delete this.propEventSubscriptions[key];
      }
      const listener = props['on' + key];
      if (listener) this.propEventSubscriptions[key] = this.on(key, listener);
    }
    this.prevMotionValues = this.updateMotionValuesFromProps(this.scrapeMotionValues(props, this.prevProps || {}), this.prevMotionValues);
    this.childSubscription?.();
    this.childSubscription = undefined;
    if (isMotionValue(props.children)) {
      const mv = props.children;
      this.childSubscription = mv.on('change', (latest: any) => {
        if (this.current) this.current.textContent = `${latest}`;
      });
    }
  }

  private updateMotionValuesFromProps(next: Record<string, any>, prev: Record<string, any>): Record<string, any> {
    for (const key in next) {
      const n = next[key];
      const p = prev[key];
      if (isMotionValue(n)) {
        this.addValue(key, n);
      } else if (isMotionValue(p)) {
        this.addValue(key, motionValue(n, { owner: this }));
      } else if (p !== n) {
        if (this.hasValue(key)) {
          const existing = this.getValue(key) as MotionValue & { liveStyle?: boolean };
          if (existing.liveStyle === true) existing.jump(n);
          else if (!existing.hasAnimated) existing.set(n);
        } else {
          const latest = this.getStaticValue(key);
          this.addValue(key, motionValue(latest !== undefined ? latest : n, { owner: this }));
        }
      }
    }
    for (const key in prev) if (next[key] === undefined) this.removeValue(key);
    return next;
  }

  getProps(): Record<string, any> {
    return this.props;
  }

  getVariant(name: string): Variant | undefined {
    return this.props.variants ? this.props.variants[name] : undefined;
  }

  getDefaultTransition(): Transition | undefined {
    return this.props.transition ?? this.config.transition;
  }

  getTransformPagePoint(): any {
    return this.props.transformPagePoint ?? this.config.transformPagePoint;
  }

  getClosestVariantNode(): MotionNode | undefined {
    return this.isVariantNode ? this : this.parent ? this.parent.getClosestVariantNode() : undefined;
  }

  addVariantChild(child: MotionNode): (() => void) | undefined {
    const closest = this.getClosestVariantNode();
    if (closest) {
      closest.variantChildren?.add(child);
      return () => closest.variantChildren!.delete(child);
    }
    return undefined;
  }

  addValue(key: string, value: MotionValue): void {
    const existing = this.values.get(key);
    if (value !== existing) {
      if (existing) this.removeValue(key);
      this.bindToMotionValue(key, value);
      this.values.set(key, value);
      this.latestValues[key] = value.get();
    }
  }

  removeValue(key: string): void {
    this.values.delete(key);
    const off = this.valueSubscriptions.get(key);
    if (off) {
      off();
      this.valueSubscriptions.delete(key);
    }
    delete this.latestValues[key];
    delete this.renderState.vars[key];
    delete this.renderState.style[key];
  }

  hasValue(key: string): boolean {
    return this.values.has(key);
  }

  getValue(key: string, defaultValue?: any): MotionValue | undefined {
    if (this.props.values && this.props.values[key]) return this.props.values[key];
    let value = this.values.get(key);
    if (value === undefined && defaultValue !== undefined) {
      value = motionValue(defaultValue === null ? undefined : defaultValue, { owner: this });
      this.addValue(key, value);
    }
    return value;
  }

  /** The current value of `key`, read from the element when no motion value has it yet. */
  readValue(key: string, target?: any): any {
    let value =
      this.latestValues[key] !== undefined || !this.current
        ? this.latestValues[key]
        : (this.getBaseTargetFromProps(key) ?? readDOMValue(this.current, key, this.type === 'svg'));
    if (value !== undefined && value !== null) {
      if (typeof value === 'string' && (isNumericalString(value) || isZeroValueString(value))) value = parseFloat(value);
      else if (!findValueType(value) && complex.test(target)) value = getAnimatableNone(key, target);
      this.baseTarget[key] = isMotionValue(value) ? value.get() : value;
    }
    return isMotionValue(value) ? value.get() : value;
  }

  private getBaseTargetFromProps(key: string): any {
    if (this.type === 'svg' && this.props[key] !== undefined) return this.props[key];
    const style = styleObject(this.props.style);
    return style ? style[key] : undefined;
  }

  setBaseTarget(key: string, value: any): void {
    this.baseTarget[key] = value;
  }

  getBaseTarget(key: string): any {
    const { initial } = this.props;
    let fromInitial: any;
    if (typeof initial === 'string' || typeof initial === 'object') {
      const v = resolveVariantFromProps(this.props, initial, this.presence?.custom);
      if (v) fromInitial = v[key];
    }
    if (initial && fromInitial !== undefined) return fromInitial;
    const target = this.getBaseTargetFromProps(key);
    if (target !== undefined && !isMotionValue(target)) return target;
    return this.initialValues[key] !== undefined && fromInitial === undefined ? undefined : this.baseTarget[key];
  }

  on(event: string, cb: (...args: any[]) => void): () => void {
    if (!this.events[event]) this.events[event] = new SubscriptionManager();
    return this.events[event].add(cb);
  }

  notify(event: string, ...args: any[]): void {
    this.events[event]?.notify(...args);
  }
}

/** A style prop as an object (a server-rendered style string is parsed). */
export function styleObject(style: unknown): Record<string, any> | undefined {
  if (!style) return undefined;
  if (typeof style !== 'string') return style as Record<string, any>;
  const out: Record<string, any> = {};
  for (const part of style.split(';')) {
    const i = part.indexOf(':');
    if (i < 0) continue;
    const name = part.slice(0, i).trim();
    if (!name) continue;
    const key = name.startsWith('--') ? name : name.replace(/-([a-z])/g, (_m, c: string) => c.toUpperCase());
    out[key] = part.slice(i + 1).trim();
  }
  return out;
}

export const scaleCorrectors: Record<string, any> = {};

export function isForcedMotionValue(key: string, { layout, layoutId }: Record<string, any>): boolean {
  return transformProps.has(key) || key.startsWith('origin') || ((layout || layoutId !== undefined) && (!!scaleCorrectors[key] || key === 'opacity'));
}

/** Whether a prop is a Motion prop (never forwarded to the DOM element). */
const validMotionProps = new Set([
  'animate',
  'exit',
  'variants',
  'initial',
  'style',
  'values',
  'transition',
  'transformTemplate',
  'custom',
  'inherit',
  'onBeforeLayoutMeasure',
  'onAnimationStart',
  'onAnimationComplete',
  'onUpdate',
  'onDragStart',
  'onDrag',
  'onDragEnd',
  'onMeasureDragConstraints',
  'onDirectionLock',
  'onDragTransitionEnd',
  '_dragX',
  '_dragY',
  'onHoverStart',
  'onHoverEnd',
  'onViewportEnter',
  'onViewportLeave',
  'globalTapTarget',
  'ignoreStrict',
  'viewport',
]);

export function isValidMotionProp(key: string): boolean {
  return (
    key.startsWith('while') ||
    (key.startsWith('drag') && key !== 'draggable') ||
    key.startsWith('layout') ||
    key.startsWith('onTap') ||
    key.startsWith('onPan') ||
    key.startsWith('onLayout') ||
    validMotionProps.has(key)
  );
}

export { warnOnce };
