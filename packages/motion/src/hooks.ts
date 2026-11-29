// Motion's hooks for Krate components. A Krate component runs once, so a hook
// runs once: it creates its motion values and subscriptions and releases them
// when the component unmounts. Motion values never re-render anything; the
// elements that use them subscribe directly. Hooks whose React version
// returns a changing plain value (useInView, useCycle) return a signal getter
// here; createMotionValue / motionValueSignal / signalMotionValue bridge
// signals and motion values.

import { createEffect, createSignal, onCleanup, onMount, untrack } from '@krate/runtime';
import {
  animationControls,
  animationFrame,
  createScopedAnimate,
  createScrollMotionValues,
  inView,
  isMotionValue,
  motionTemplate,
  motionValue,
  onReducedMotionChange,
  prefersReducedMotion,
  initPrefersReducedMotion,
  hasReducedMotionListener,
  springMotionValue,
  timeMotionValue,
  trackScroll,
  transformMotionValue,
  velocityMotionValue,
  WillChangeMotionValue,
  wrap,
  type AnimateFunction,
  type AnimationScope,
  type InterpolateOptions,
  type LegacyAnimationControls,
  type MotionValue,
  type MotionValueEventCallbacks,
  type ScrollMotionValues,
  type ScrollOffset,
  type SpringOptions,
} from '@krate/motion/engine';
import { createDragControls, type DragControls } from '@krate/motion/engine/drag';

type RefLike<T = Element> = { current: T | null } | (() => T | null | undefined) | T | null | undefined;

function resolveRef<T>(ref: RefLike<T>): T | null | undefined {
  if (ref == null) return ref as null | undefined;
  if (typeof ref === 'function') return (ref as () => T | null | undefined)();
  if (typeof ref === 'object' && 'current' in (ref as object)) return (ref as { current: T | null }).current;
  return ref as T;
}

/** A motion value; read it with .get(), write it with .set(). */
export function useMotionValue<T>(initial: T): MotionValue<T> {
  return motionValue(initial);
}

/** Krate-style name of useMotionValue. */
export const createMotionValue: <T>(initial: T) => MotionValue<T> = useMotionValue;

export function useTransform<I, O>(value: MotionValue<I>, inputRange: number[], outputRange: O[], options?: InterpolateOptions<O>): MotionValue<O>;
export function useTransform<I, O>(value: MotionValue<I>, transformer: (v: I) => O): MotionValue<O>;
export function useTransform<O>(values: MotionValue<any>[], transformer: (v: any[]) => O): MotionValue<O>;
export function useTransform<O>(compute: () => O): MotionValue<O>;
/** A motion value mapped from others: by range, by function, or computed from the values it reads. */
export function useTransform(input: any, rangeOrFn?: any, outputRange?: any[], options?: any): MotionValue<any> {
  const value = transformMotionValue(input, rangeOrFn, outputRange, options);
  onCleanup(() => value.destroy());
  return value;
}

/** A motion value that springs to the values set on it (or that `source` takes). */
export function useSpring(source: MotionValue<any> | number | string, options?: SpringOptions): MotionValue<any> {
  const value = springMotionValue(source, options);
  onCleanup(() => value.destroy());
  return value;
}

/** A motion value of another one's velocity. */
export function useVelocity(value: MotionValue<number>): MotionValue<number> {
  const v = velocityMotionValue(value);
  onCleanup(() => v.destroy());
  return v;
}

/** A string motion value from a template of motion values: useMotionTemplate`blur(${blur}px)`. */
export function useMotionTemplate(fragments: TemplateStringsArray, ...values: Array<MotionValue<any> | string | number>): MotionValue<string> {
  const v = motionTemplate(fragments, ...values);
  onCleanup(() => v.destroy());
  return v;
}

/** Calls `callback` on an event of a motion value ("change", "animationStart", ...) until unmount. */
export function useMotionValueEvent<V, E extends keyof MotionValueEventCallbacks<V>>(value: MotionValue<V>, event: E, callback: MotionValueEventCallbacks<V>[E]): void {
  onCleanup(value.on(event, callback));
}

/** Time in ms since the component mounted, updated every frame. */
export function useTime(): MotionValue<number> {
  const [t, stop] = timeMotionValue();
  onCleanup(stop);
  return t;
}

/** Calls `callback(time, delta)` every frame while the component is mounted. */
export function useAnimationFrame(callback: (time: number, delta: number) => void): void {
  onMount(() => {
    onCleanup(animationFrame(callback));
  });
}

/** Krate-style name of useAnimationFrame. */
export const createAnimationFrame: (callback: (time: number, delta: number) => void) => void = useAnimationFrame;

export interface UseScrollOptions {
  container?: RefLike;
  target?: RefLike;
  offset?: ScrollOffset;
  axis?: 'x' | 'y';
}

/** Scroll position and progress of the page or of `container`, tracking `target` through `offset`. */
export function useScroll({ container, target, ...options }: UseScrollOptions = {}): ScrollMotionValues {
  const values = createScrollMotionValues();
  onMount(() => {
    onCleanup(trackScroll(values, { ...options, container: (resolveRef(container) as Element) || undefined, target: (resolveRef(target) as Element) || undefined }));
  });
  return values;
}

export interface UseInViewOptions {
  root?: RefLike;
  margin?: string;
  amount?: 'some' | 'all' | number;
  once?: boolean;
  initial?: boolean;
}

/** Whether `ref`'s element is in the viewport, as a signal getter. */
export function useInView(ref: RefLike, { root, margin, amount, once = false, initial = false }: UseInViewOptions = {}): () => boolean {
  const [isInView, setInView] = createSignal(initial);
  onMount(() => {
    const el = resolveRef(ref) as Element | null | undefined;
    if (!el) return;
    const stop = inView(
      el,
      () => {
        setInView(true);
        return once ? undefined : () => setInView(false);
      },
      { root: (resolveRef(root) as Element) || undefined, margin, amount },
    );
    onCleanup(stop);
  });
  return isInView;
}

/** `useAnimate()`: a scope ref and `animate` limited to it (selectors match inside the scope). */
export function useAnimate<T extends Element = any>(): [AnimationScope<T>, AnimateFunction] {
  const scope = { current: null as unknown as T, animations: [] as any[] };
  const animate = createScopedAnimate(scope);
  onCleanup(() => {
    for (const a of scope.animations) a.stop();
    scope.animations.length = 0;
  });
  return [scope, animate];
}

/** Controls for the `animate` prop of one or more elements: controls.start(...). */
export function useAnimationControls(): LegacyAnimationControls {
  const controls = animationControls();
  onMount(() => {
    onCleanup(controls.mount());
  });
  return controls;
}

export const useAnimation: () => LegacyAnimationControls = useAnimationControls;

/** Controls that start a drag of the elements they are passed to, from any pointerdown. */
export function useDragControls(): DragControls {
  return createDragControls();
}

/** Cycles through `items`: `const [x, cycleX] = useCycle(0, 50, 100)`, with `x()` the current item. */
export function useCycle<T>(...items: T[]): [() => T, (next?: number) => void] {
  let index = 0;
  const [item, setItem] = createSignal<T>(items[0]);
  const cycle = (next?: number): void => {
    index = typeof next !== 'number' ? wrap(0, items.length, index + 1) : next;
    setItem(() => items[index]);
  };
  return [item, cycle];
}

/** Whether the device asks for reduced motion (null on the server). */
export function useReducedMotion(): boolean | null {
  if (!hasReducedMotionListener.current) initPrefersReducedMotion();
  return prefersReducedMotion.current;
}

/** The device's reduced-motion setting as a signal getter that follows changes. */
export function createReducedMotion(): () => boolean | null {
  const [reduced, setReduced] = createSignal(useReducedMotion());
  onCleanup(onReducedMotionChange((v) => setReduced(v)));
  return reduced;
}

/** A will-change motion value for `style={{ willChange }}`: "transform" once a transform animates. */
export function useWillChange(): WillChangeMotionValue {
  return new WillChangeMotionValue('auto');
}

/**
 * Whether the component is present. In a Krate page an exit is driven by the
 * motion elements themselves, so this is always true; see the docs.
 */
export function useIsPresent(): boolean {
  return true;
}

/** `[isPresent, safeToRemove]`; see useIsPresent. */
export function usePresence(): [boolean, () => void] {
  return [true, () => {}];
}

/** A signal getter that follows a motion value (updated once per frame at most). */
export function motionValueSignal<V>(value: MotionValue<V>): () => V {
  const [get, set] = createSignal<V>(value.get());
  onCleanup(value.on('change', (v) => set(() => v)));
  return get;
}

/** A motion value that follows a signal getter (or any expression reading signals). */
export function signalMotionValue<V>(read: () => V): MotionValue<V> {
  const value = motionValue(untrack(read));
  const dispose = createEffect(() => {
    const v = read();
    untrack(() => value.set(v));
  });
  onCleanup(() => {
    dispose();
    value.destroy();
  });
  return value;
}

export { isMotionValue };
