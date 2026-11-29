// The hooks whose React version returns a changing plain value, for Krate
// components: they return a derived getter from the page runtime. Krate
// code calls it (`inView()`); React-style code the compiler turns into a
// Krate component reads it as the value (a derived getter is what that code
// reads hook results through), so both run as written. They live in the
// engine so the compiler takes them as opaque calls.

import { inView } from './gestures.js';
import type { MotionValue } from './motion-value.js';
import { hasReducedMotionListener, initPrefersReducedMotion, onReducedMotionChange, prefersReducedMotion } from './node.js';
import { wrap } from './utils.js';

type Getter<T> = () => T;

function signal<T>(initial: T): [Getter<T>, (v: T) => void] {
  if (typeof (globalThis as any).createSignal !== 'function') {
    let v = initial;
    return [() => v, (n: T) => (v = n)];
  }
  const [get, set] = (globalThis as any).createSignal(initial);
  return [get, (v: T) => set(() => v)];
}

function derived<T>(fn: () => T): Getter<T> {
  return typeof (globalThis as any).krateDerived === 'function' ? (globalThis as any).krateDerived(fn) : fn;
}

function cleanup(fn: () => void): void {
  if (typeof (globalThis as any).onCleanup === 'function') (globalThis as any).onCleanup(fn);
}

function mounted(fn: () => void): void {
  if (typeof (globalThis as any).onMount === 'function') (globalThis as any).onMount(fn);
  else queueMicrotask(fn);
}

type RefLike<T = Element> = { current: T | null } | (() => T | null | undefined) | T | null | undefined;

function resolveRef<T>(ref: RefLike<T>): T | null | undefined {
  if (ref == null) return ref as null | undefined;
  if (typeof ref === 'function') return (ref as () => T | null | undefined)();
  if (typeof ref === 'object' && 'current' in (ref as object)) return (ref as { current: T | null }).current;
  return ref as T;
}

export interface UseInViewOptions {
  root?: RefLike;
  margin?: string;
  amount?: 'some' | 'all' | number;
  once?: boolean;
  initial?: boolean;
}

/** Whether `ref`'s element is in the viewport (a getter in Krate code). */
export function useInView(ref: RefLike, { root, margin, amount, once = false, initial = false }: UseInViewOptions = {}): Getter<boolean> {
  const [isInView, setInView] = signal(initial);
  mounted(() => {
    const el = resolveRef(ref) as Element | null | undefined;
    if (!el || typeof IntersectionObserver === 'undefined') return;
    cleanup(
      inView(
        el,
        () => {
          setInView(true);
          return once ? undefined : () => setInView(false);
        },
        { root: (resolveRef(root) as Element) || undefined, margin, amount },
      ),
    );
  });
  return derived(isInView);
}

/**
 * `const [x, cycleX] = useCycle(0, 50, 100)`: in Krate code `x` is a getter;
 * React-style code reads the current item.
 */
export function useCycle<T>(...items: T[]): Getter<[T, (next?: number) => void]> & [Getter<T>, (next?: number) => void] {
  let index = 0;
  const [item, setItem] = signal<T>(items[0]);
  const cycle = (next?: number): void => {
    index = typeof next !== 'number' ? wrap(0, items.length, index + 1) : next;
    setItem(items[index]);
  };
  const result = derived(() => [item(), cycle] as [T, (next?: number) => void]) as any;
  result[0] = item;
  result[1] = cycle;
  result[Symbol.iterator] = function* () {
    yield item;
    yield cycle;
  };
  return result;
}

/** The device's reduced-motion setting, following changes (a getter in Krate code). */
export function createReducedMotion(): Getter<boolean | null> {
  if (!hasReducedMotionListener.current) initPrefersReducedMotion();
  const [reduced, setReduced] = signal(prefersReducedMotion.current);
  cleanup(onReducedMotionChange((v) => setReduced(v)));
  return derived(reduced);
}

/** A getter that follows a motion value (Krate code reads it in text and attributes). */
export function motionValueSignal<V>(value: MotionValue<V>): Getter<V> {
  const [get, set] = signal<V>(value.get());
  cleanup(value.on('change', (v) => set(v)));
  return derived(get);
}
