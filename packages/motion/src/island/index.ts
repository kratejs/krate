// @krate/motion inside a Preact island.
//
// A "use client" component of a server-rendered page runs as a Preact island
// (React semantics on preact/compat), and the build points its @krate/motion
// imports here. The API is motion/react's, rendered by Preact over the same
// engine the Krate build uses: a motion component creates a MotionNode, its
// server render is the node's initial state, and contexts carry variants,
// presence, MotionConfig, LayoutGroup and LazyMotion as in framer-motion
// (MIT, Copyright (c) 2018 Framer B.V.), see NOTICE.

import { cloneElement, createContext, createElement, Fragment, options, toChildArray, type ComponentChildren, type VNode } from 'preact';
import { forwardRef } from 'preact/compat';
import { useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import {
  animationControls,
  animationFrame,
  buildHTMLStyles,
  buildSVGAttrs,
  createRenderState,
  createReorderGroup,
  createScopedAnimate,
  createScrollMotionValues,
  hasReducedMotionListener,
  initPrefersReducedMotion,
  inView,
  isForcedMotionValue,
  isMotionValue,
  isSVGComponent,
  isValidMotionProp,
  makeLatestValues,
  motionTemplate,
  motionValue,
  MotionNode,
  prefersReducedMotion,
  springMotionValue,
  styleObject,
  timeMotionValue,
  trackScroll,
  transformMotionValue,
  velocityMotionValue,
  WillChangeMotionValue,
  wrap,
  childVariantContext,
  type AnimateFunction,
  type AnimationScope,
  type FeatureDefinition,
  type LegacyAnimationControls,
  type MotionValue,
  type MotionValueEventCallbacks,
  type ReorderContext,
  type ScrollMotionValues,
  type ScrollOffset,
  type SpringOptions,
  type InterpolateOptions,
} from '@krate/motion/engine';
import { gestureFeatures } from '@krate/motion/engine/gestures';
import { createDragControls, dragFeatures, type DragControls } from '@krate/motion/engine/drag';
import { layoutDidUpdate, layoutFeatures, layoutWillUpdate } from '@krate/motion/engine/layout';
import type { AnimatePresenceProps, LayoutGroupProps, MotionConfigProps, MotionProps } from '../types.js';

export type * from '../types.js';

type AnyProps = Record<string, any>;
type Features = Record<string, FeatureDefinition | undefined>;

// Contexts

export interface MotionContextValue {
  node?: MotionNode | null;
}

export interface PresenceContextValue {
  id: string;
  isPresent: boolean;
  initial?: false;
  custom?: any;
  onExitComplete?: (id: string) => void;
  register: (id: string) => () => void;
}

export interface MotionConfigContextValue {
  transition?: any;
  reducedMotion?: 'user' | 'always' | 'never';
  transformPagePoint?: (p: { x: number; y: number }) => { x: number; y: number };
  isStatic?: boolean;
  nonce?: string;
}

export interface LazyContextValue {
  features?: Features;
  strict: boolean;
}

export const MotionContext = createContext<MotionContextValue>({});
export const PresenceContext = createContext<PresenceContextValue | null>(null);
export const MotionConfigContext = createContext<MotionConfigContextValue>({ reducedMotion: 'never' });
export const LayoutGroupContext = createContext<{ id?: string; forceRender?: () => void }>({});
export const LazyContext = createContext<LazyContextValue>({ strict: false });

// Layout updates: Preact changes the DOM while it renders a queued update,
// so every layout element is measured before the queue runs and after it.
const g = globalThis as { __krateMotionIsland?: boolean };
if (typeof document !== 'undefined' && !g.__krateMotionIsland) {
  g.__krateMotionIsland = true;
  const prev = options.debounceRendering;
  const defer = (cb: () => void): void => {
    if (prev) prev(cb);
    else void Promise.resolve().then(cb);
  };
  options.debounceRendering = (cb: () => void) =>
    defer(() => {
      layoutWillUpdate();
      cb();
      layoutDidUpdate();
    });
}

const unitless = new Set(['animationIterationCount', 'aspectRatio', 'columnCount', 'flex', 'flexGrow', 'flexShrink', 'fontWeight', 'lineClamp', 'lineHeight', 'opacity', 'order', 'orphans', 'tabSize', 'widows', 'zIndex', 'zoom', 'fillOpacity', 'floodOpacity', 'stopOpacity', 'strokeDasharray', 'strokeDashoffset', 'strokeMiterlimit', 'strokeOpacity', 'strokeWidth', 'scale']);

function filterProps(props: AnyProps, isDom: boolean, forwardMotionProps: boolean): AnyProps {
  const out: AnyProps = {};
  for (const key in props) {
    if (key === 'values' && typeof props.values === 'object') continue;
    if (key === 'children' || key === 'style') continue;
    if (!isValidMotionProp(key) || (forwardMotionProps && isValidMotionProp(key)) || (!isDom && !isValidMotionProp(key)) || (props.draggable && key.startsWith('onDrag'))) {
      out[key] = props[key];
    }
  }
  return out;
}

const allFeatures: Features = { ...gestureFeatures, ...dragFeatures, ...layoutFeatures };

function useLayoutId(props: AnyProps): string | undefined {
  const groupId = useContext(LayoutGroupContext).id;
  return groupId && props.layoutId !== undefined ? groupId + '-' + props.layoutId : props.layoutId;
}

let presenceIds = 0;

function createMotionComponent(Component: any, { forwardMotionProps = false }: { forwardMotionProps?: boolean } = {}, preloaded?: Features): any {
  const isSVG = isSVGComponent(Component);
  const isDom = typeof Component === 'string';
  function MotionComponent(props: AnyProps, externalRef: any) {
    const config = useContext(MotionConfigContext);
    const configAndProps: AnyProps = { ...props, layoutId: useLayoutId(props) };
    if (configAndProps.transition === undefined && config.transition !== undefined) configAndProps.transition = config.transition;
    if (configAndProps.transformPagePoint === undefined && config.transformPagePoint) configAndProps.transformPagePoint = config.transformPagePoint;
    const parent = useContext(MotionContext).node ?? null;
    const presence = useContext(PresenceContext);
    const lazy = useContext(LazyContext);
    if (preloaded && lazy.strict && !props.ignoreStrict) {
      throw new Error('@krate/motion: you have rendered a `motion` component within a `LazyMotion` component with strict mode. Use `m` instead.');
    }
    const features = preloaded || lazy.features || {};
    const nodeRef = useRef<MotionNode | null>(null);
    if (!nodeRef.current) {
      nodeRef.current = new MotionNode({
        parent,
        props: configAndProps,
        presence,
        config,
        blockInitialAnimation: presence ? presence.initial === false : false,
        tag: typeof Component === 'string' ? Component : 'div',
        svg: isSVG,
        features,
      });
    }
    const node = nodeRef.current;
    const exitId = useRef('');
    if (!exitId.current) exitId.current = 'm' + ++presenceIds;
    const mounted = useRef(false);
    const prevPresent = useRef(presence ? presence.isPresent : true);

    // The first render is the node's initial state (also on the server).
    const visual = useMemo(() => {
      const state = createRenderState();
      if (isSVG) {
        buildSVGAttrs(state, node.latestValues, typeof Component === 'string' && Component.toLowerCase() === 'svg', configAndProps.transformTemplate, styleObject(props.style));
        return { attrs: state.attrs, style: { ...state.vars, ...state.style } };
      }
      buildHTMLStyles(state, node.latestValues, configAndProps.transformTemplate);
      return { attrs: {}, style: { ...state.vars, ...state.style } };
    }, []);
    const raw: AnyProps = {};
    const styleProp = styleObject(props.style) || {};
    for (const key in styleProp) {
      const v = styleProp[key];
      if (!isMotionValue(v) && !isForcedMotionValue(key, configAndProps)) raw[key] = v;
    }
    const style: AnyProps = { ...raw, ...visual.style };
    const domProps: AnyProps = { ...filterProps(props, isDom, forwardMotionProps), ...visual.attrs };
    if (props.drag && props.dragListener !== false) {
      domProps.draggable = false;
      style.userSelect = style.WebkitUserSelect = style.WebkitTouchCallout = 'none';
      style.touchAction = props.drag === true ? 'none' : `pan-${props.drag === 'x' ? 'y' : 'x'}`;
    }
    if (props.tabIndex === undefined && (props.onTap || props.onTapStart || props.whileTap)) domProps.tabIndex = 0;
    for (const key in style) {
      const v = style[key];
      if (typeof v === 'number' && v !== 0 && !unitless.has(key) && !key.startsWith('--')) style[key] = v + 'px';
    }
    domProps.style = style;

    const ref = useCallback(
      (el: any) => {
        if (el) {
          node.mount(el);
        } else {
          node.unmount();
        }
        if (typeof externalRef === 'function') externalRef(el);
        else if (externalRef && typeof externalRef === 'object') externalRef.current = el;
      },
      [node],
    );
    domProps.ref = ref;
    if (isMotionValue(props.children)) domProps.children = props.children.get();
    else domProps.children = props.children;

    useLayoutEffect(() => {
      if (mounted.current) node.update(configAndProps, presence);
      mounted.current = true;
      node.updateFeatures();
      node.scheduleRenderMicrotask();
      const isPresent = presence ? presence.isPresent : true;
      if (prevPresent.current && !isPresent && presence) {
        const done = presence.onExitComplete;
        void node.animationState.setActive('exit', true).then(() => done?.(exitId.current));
      } else if (!prevPresent.current && isPresent) {
        void node.animationState.setActive('exit', false);
      }
      prevPresent.current = isPresent;
    });
    useEffect(() => {
      void node.animationState.animateChanges();
      node.enteringChildren = undefined;
    });
    useEffect(() => {
      if (!presence) return undefined;
      return presence.register(exitId.current);
    }, []);

    const context = useMemo(() => ({ node }), [node]);
    return createElement(MotionContext.Provider, { value: context }, createElement(Component, domProps));
  }
  return forwardRef(MotionComponent as any);
}

type MotionNamespace = { [tag: string]: any } & {
  create: (component: any, options?: { forwardMotionProps?: boolean }) => any;
};

function makeNamespace(preloaded?: Features): MotionNamespace {
  const cache = new Map<unknown, any>();
  const create = (component: any, opts?: { forwardMotionProps?: boolean }) => {
    if (!opts && cache.has(component)) return cache.get(component);
    const c = createMotionComponent(component, opts, preloaded);
    if (!opts) cache.set(component, c);
    return c;
  };
  const fn = Object.assign((component: any, opts?: { forwardMotionProps?: boolean }) => create(component, opts), { create });
  return new Proxy(fn, {
    get(target, key: string | symbol) {
      if (typeof key !== 'string' || key in target) return (target as any)[key];
      return create(key);
    },
  }) as MotionNamespace;
}

/** `motion.div` and every element, with all features; `motion.create(Component)`. */
export const motion: MotionNamespace = /*@__PURE__*/ makeNamespace(allFeatures);
/** The same elements with only the features a LazyMotion loads. */
export const m: MotionNamespace = /*@__PURE__*/ makeNamespace();

export interface FeatureBundle {
  readonly __features: Features;
}

/** Animations and gestures. */
export const domAnimation: FeatureBundle = { __features: gestureFeatures };
/** Animations only. */
export const domMin: FeatureBundle = { __features: {} };
/** Animations, gestures, drag and layout. */
export const domMax: FeatureBundle = { __features: allFeatures };

export function LazyMotion({ children, features, strict = false }: { children?: ComponentChildren; features: FeatureBundle | (() => Promise<FeatureBundle | { default: FeatureBundle }>); strict?: boolean }) {
  const [loaded, setLoaded] = useState<Features | undefined>(typeof features === 'function' ? undefined : features.__features);
  useEffect(() => {
    if (typeof features !== 'function') return;
    void features().then((f: any) => setLoaded((f.default || f).__features));
  }, []);
  return createElement(LazyContext.Provider, { value: { features: loaded, strict } }, children);
}

export function MotionConfig({ children, ...props }: MotionConfigProps) {
  const parent = useContext(MotionConfigContext);
  const value = { ...parent, ...props };
  if (props.transition && parent.transition && props.transition.inherit) value.transition = { ...parent.transition, ...props.transition };
  return createElement(MotionConfigContext.Provider, { value: value as MotionConfigContextValue }, children);
}

export function LayoutGroup({ children, id, inherit = true }: LayoutGroupProps) {
  const parent = useContext(LayoutGroupContext);
  const [, force] = useState(0);
  const groupId = inherit === true && parent.id && id ? parent.id + '-' + id : id ?? (inherit !== false ? parent.id : undefined);
  const value = useMemo(() => ({ id: groupId, forceRender: () => force((n) => n + 1) }), [groupId]);
  return createElement(LayoutGroupContext.Provider, { value }, children);
}

// AnimatePresence

const keyOf = (child: VNode): string => String(child.key ?? '');
const onlyElements = (children: ComponentChildren): VNode[] => toChildArray(children).filter((c): c is VNode => typeof c === 'object' && c !== null);

function PresenceChild({ children, initial, isPresent, onExitComplete, custom, mode }: { children?: any; initial?: false; isPresent: boolean; onExitComplete?: () => void; custom?: any; mode: string }) {
  const registered = useRef(new Map<string, boolean>()).current;
  const id = useId();
  const context = useMemo<PresenceContextValue>(
    () => ({
      id,
      initial,
      isPresent,
      custom,
      onExitComplete: (childId: string) => {
        registered.set(childId, true);
        for (const done of registered.values()) if (!done) return;
        onExitComplete?.();
      },
      register: (childId: string) => {
        registered.set(childId, false);
        return () => registered.delete(childId);
      },
    }),
    [isPresent, onExitComplete, custom],
  );
  useMemo(() => {
    registered.forEach((_v, key) => registered.set(key, false));
  }, [isPresent]);
  useEffect(() => {
    if (!isPresent && !registered.size) onExitComplete?.();
  }, [isPresent]);
  let child: VNode = children as VNode;
  if (mode === 'popLayout') child = createElement(PopChild, { isPresent }, children) as VNode;
  return createElement(PresenceContext.Provider, { value: context }, child);
}

function PopChild({ children, isPresent }: { children?: any; isPresent: boolean }) {
  const ref = useRef<HTMLElement | null>(null);
  const childRef = ((children as VNode).props as AnyProps).ref ?? (children as any).ref;
  const setRef = useCallback(
    (el: HTMLElement | null) => {
      ref.current = el;
      if (typeof childRef === 'function') childRef(el);
      else if (childRef && typeof childRef === 'object') childRef.current = el;
    },
    [childRef],
  );
  useLayoutEffect(() => {
    const el = ref.current;
    if (isPresent || !el) return;
    const { offsetWidth: width, offsetHeight: height, offsetTop: top, offsetLeft: left } = el;
    if (!width || !height) return;
    el.style.setProperty('position', 'absolute', 'important');
    el.style.setProperty('width', width + 'px', 'important');
    el.style.setProperty('height', height + 'px', 'important');
    el.style.setProperty('top', top + 'px', 'important');
    el.style.setProperty('left', left + 'px', 'important');
  }, [isPresent]);
  return cloneElement(children as VNode, { ref: setRef });
}

/** Keeps removed children rendered until their exit animations finish. */
export function AnimatePresence({ children, custom, initial = true, onExitComplete, mode = 'sync', propagate = false }: AnimatePresenceProps) {
  const parentPresence = useContext(PresenceContext);
  const isParentPresent = parentPresence ? parentPresence.isPresent : true;
  const present = useMemo(() => onlyElements(children), [children]);
  const presentKeys = propagate && !isParentPresent ? [] : present.map(keyOf);
  const isInitialRender = useRef(true);
  const pending = useRef(present);
  const exitComplete = useRef(new Map<string, boolean>()).current;
  // Preact commits a render that returns null (React discards it when the
  // render also sets state), so the children are diffed into refs here.
  const diffed = useRef(present);
  const renderedRef = useRef(present);
  const [, force] = useState(0);
  const { forceRender } = useContext(LayoutGroupContext);
  if (present !== diffed.current) {
    let next = [...present];
    const exiting: VNode[] = [];
    const prev = renderedRef.current;
    for (let i = 0; i < prev.length; i++) {
      const child = prev[i];
      if (!presentKeys.includes(keyOf(child))) {
        next.splice(i, 0, child);
        exiting.push(child);
      }
    }
    if (mode === 'wait' && exiting.length) next = exiting;
    renderedRef.current = onlyElements(next);
    diffed.current = present;
  }
  const rendered = renderedRef.current;
  useLayoutEffect(() => {
    isInitialRender.current = false;
    pending.current = present;
    for (const child of rendered) {
      const key = keyOf(child);
      if (!presentKeys.includes(key)) {
        if (exitComplete.get(key) !== true) exitComplete.set(key, false);
      } else {
        exitComplete.delete(key);
      }
    }
  }, [rendered, presentKeys.length, presentKeys.join('-')]);
  return createElement(
    Fragment,
    null,
    rendered.map((child) => {
      const key = keyOf(child);
      const isPresent = propagate && !isParentPresent ? false : present === rendered || presentKeys.includes(key);
      const onExit = (): void => {
        if (!exitComplete.has(key)) return;
        exitComplete.set(key, true);
        for (const done of exitComplete.values()) if (!done) return;
        forceRender?.();
        renderedRef.current = pending.current;
        diffed.current = pending.current;
        force((n) => n + 1);
        if (propagate && parentPresence) parentPresence.onExitComplete?.(parentPresence.id);
        onExitComplete?.();
      };
      return createElement(
        PresenceChild,
        { key, isPresent, initial: !isInitialRender.current || initial ? undefined : false, custom, mode, onExitComplete: isPresent ? undefined : onExit },
        child,
      );
    }),
  );
}

// Reorder

const ReorderContext = createContext<ReorderContext<any> | null>(null);

function ReorderGroup({ as = 'ul', axis = 'y', onReorder, values, children, ...props }: AnyProps, ref: any) {
  const latest = useRef({ axis, values, onReorder });
  latest.current = { axis, values, onReorder };
  const ctx = useMemo(() => createReorderGroup(() => latest.current), []);
  return createElement(motion.create(as), { ...props, ref }, createElement(ReorderContext.Provider, { value: ctx }, children));
}

function useDefaultMotionValue(value: any, initial = 0): MotionValue {
  const fallback = useMotionValue(initial);
  return isMotionValue(value) ? value : fallback;
}

function ReorderItem({ children, style = {}, value, as = 'li', onDrag, layout = true, ...props }: AnyProps, ref: any) {
  const group = useContext(ReorderContext);
  const x = useDefaultMotionValue(style.x);
  const y = useDefaultMotionValue(style.y);
  const zIndex = useTransform([x, y], ([lx, ly]: number[]) => (lx || ly ? 1 : 'unset'));
  const axis = group ? group.axis : 'y';
  return createElement(
    motion.create(as),
    {
      drag: axis,
      ...props,
      dragSnapToOrigin: true,
      style: { ...style, x, y, zIndex },
      layout,
      onDrag: (event: PointerEvent, info: any) => {
        const { velocity } = info;
        if (velocity[axis] && group) group.updateOrder(value, axis === 'x' ? x.get() : y.get(), velocity[axis]);
        onDrag?.(event, info);
      },
      onLayoutMeasure: (box: any) => group?.registerItem(value, box),
      ref,
    },
    children,
  );
}

export const Reorder = { Group: forwardRef(ReorderGroup as any) as any, Item: forwardRef(ReorderItem as any) as any };

// Hooks

function useConstant<T>(make: () => T): T {
  const ref = useRef<{ v: T } | null>(null);
  if (!ref.current) ref.current = { v: make() };
  return ref.current.v;
}

export function useMotionValue<T>(initial: T): MotionValue<T> {
  return useConstant(() => motionValue(initial));
}

export function useTransform(input: any, rangeOrFn?: any, outputRange?: any[], options?: InterpolateOptions<any>): MotionValue<any> {
  const value = useConstant(() => transformMotionValue(input, rangeOrFn, outputRange, options));
  useEffect(() => () => value.destroy(), []);
  return value;
}

export function useSpring(source: MotionValue<any> | number | string, options?: SpringOptions): MotionValue<any> {
  const value = useConstant(() => springMotionValue(source, options));
  const isStatic = useContext(MotionConfigContext).isStatic;
  useEffect(() => () => value.destroy(), []);
  useEffect(() => {
    if (!isStatic && !isMotionValue(source)) value.set(source);
  }, [source]);
  return value;
}

export function useVelocity(value: MotionValue<number>): MotionValue<number> {
  const v = useConstant(() => velocityMotionValue(value));
  useEffect(() => () => v.destroy(), []);
  return v;
}

export function useMotionTemplate(fragments: TemplateStringsArray, ...values: Array<MotionValue<any> | string | number>): MotionValue<string> {
  const v = useConstant(() => motionTemplate(fragments, ...values));
  useEffect(() => () => v.destroy(), []);
  return v;
}

export function useMotionValueEvent<V, E extends keyof MotionValueEventCallbacks<V>>(value: MotionValue<V>, event: E, callback: MotionValueEventCallbacks<V>[E]): void {
  useLayoutEffect(() => value.on(event, callback), [value, event, callback]);
}

export function useTime(): MotionValue<number> {
  const [t, stop] = useConstant(() => timeMotionValue());
  useEffect(() => stop, []);
  return t;
}

export function useAnimationFrame(callback: (time: number, delta: number) => void): void {
  const latest = useRef(callback);
  latest.current = callback;
  useEffect(() => animationFrame((t, d) => latest.current(t, d)), []);
}

type RefObject<T> = { current: T | null };

export function useScroll({ container, target, ...options }: { container?: RefObject<Element>; target?: RefObject<Element>; offset?: ScrollOffset; axis?: 'x' | 'y' } = {}): ScrollMotionValues {
  const values = useConstant(createScrollMotionValues);
  useLayoutEffect(
    () => trackScroll(values, { ...options, container: container?.current || undefined, target: target?.current || undefined }),
    [container, target, JSON.stringify(options.offset)],
  );
  return values;
}

export function useInView(ref: RefObject<Element>, { root, margin, amount, once = false, initial = false }: { root?: RefObject<Element>; margin?: string; amount?: 'some' | 'all' | number; once?: boolean; initial?: boolean } = {}): boolean {
  const [isInView, setInView] = useState(initial);
  useEffect(() => {
    if (!ref.current || (once && isInView)) return undefined;
    return inView(
      ref.current,
      () => {
        setInView(true);
        return once ? undefined : () => setInView(false);
      },
      { root: (root && root.current) || undefined, margin, amount },
    );
  }, [root, ref, margin, once, amount]);
  return isInView;
}

export function useAnimate<T extends Element = any>(): [AnimationScope<T>, AnimateFunction] {
  const scope = useConstant(() => ({ current: null as unknown as T, animations: [] as any[] }));
  const animate = useConstant(() => createScopedAnimate(scope));
  useEffect(
    () => () => {
      for (const a of scope.animations) a.stop();
      scope.animations.length = 0;
    },
    [],
  );
  return [scope, animate];
}

export function useAnimationControls(): LegacyAnimationControls {
  const controls = useConstant(animationControls);
  useLayoutEffect(controls.mount, []);
  return controls;
}

export const useAnimation: () => LegacyAnimationControls = useAnimationControls;

export function useDragControls(): DragControls {
  return useConstant(createDragControls);
}

export function useCycle<T>(...items: T[]): [T, (next?: number) => void] {
  const index = useRef(0);
  const [item, setItem] = useState(items[index.current]);
  const cycle = useCallback((next?: number) => {
    index.current = typeof next !== 'number' ? wrap(0, items.length, index.current + 1) : next;
    setItem(() => items[index.current]);
  }, [items.length, ...items]);
  return [item, cycle];
}

export function useReducedMotion(): boolean | null {
  if (!hasReducedMotionListener.current) initPrefersReducedMotion();
  const [reduced] = useState(prefersReducedMotion.current);
  return reduced;
}

export function useReducedMotionConfig(): boolean | null {
  const reduced = useReducedMotion();
  const { reducedMotion } = useContext(MotionConfigContext);
  return reducedMotion === 'never' ? false : reducedMotion === 'always' ? true : reduced;
}

export function useWillChange(): WillChangeMotionValue {
  return useConstant(() => new WillChangeMotionValue('auto'));
}

export function usePresence(subscribe = true): [true] | [false, () => void] | [true, null] {
  const context = useContext(PresenceContext);
  const id = useId();
  useEffect(() => {
    if (context && subscribe) return context.register(id);
    return undefined;
  }, [subscribe]);
  const safeToRemove = useCallback(() => {
    if (subscribe && context && context.onExitComplete) context.onExitComplete(id);
  }, [id, context && context.onExitComplete, subscribe]);
  if (context === null) return [true, null];
  return !context.isPresent && context.onExitComplete ? [false, safeToRemove] : [true];
}

export function useIsPresent(): boolean {
  const context = useContext(PresenceContext);
  return context === null ? true : context.isPresent;
}

export function usePresenceData(): any {
  const context = useContext(PresenceContext);
  return context ? context.custom : undefined;
}

export { isMotionValue, makeLatestValues, childVariantContext };
export type { MotionProps };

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
} from '@krate/motion/engine';
export { DragControls } from '@krate/motion/engine/drag';
export type { AnimationPlaybackControls, AnimationScope, Easing, EasingDefinition, ScrollInfo, ScrollOffset, SpringOptions, LegacyAnimationControls, Transition } from '@krate/motion/engine';
export type { PanInfo, Point } from '@krate/motion/engine/drag';
export type { EventInfo } from '@krate/motion/engine';
